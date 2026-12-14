# Releasing

Releases are **manual and deliberate**. Nothing publishes on a push: the
release workflow runs only from `workflow_dispatch`, and even then it builds
without publishing unless `publish` is checked.

## Cutting a release

1. **Make sure CI is green on the commit you are releasing.** Check the *CI*
   workflow run for that commit, not just that the branch looks fine. If the
   latest run is queued or reports jobs that ran no steps, the run did not
   execute — see the note at the bottom.

2. **Bump the version** in `Cargo.toml` (`[workspace.package] version`), and add
   a `CHANGELOG.md` entry. The CLI reads its version from there, and the
   handshake reports it to peers.

3. **Tag it** (annotated, not lightweight):

   ```bash
   git tag -a v0.1.0 -m "mwri-drop 0.1.0"
   git push origin main --tags
   ```

4. **Run the workflow**: Actions → *Release* → *Run workflow*, with `tag` set to
   the tag you just pushed. Leave `publish` unchecked for a dry run; the
   artifacts will still be uploaded to the run, just not attached to a release.

## Artifacts

| Target | Archive | Notes |
| --- | --- | --- |
| `x86_64-pc-windows-msvc` | `mwri-drop-windows-x64.zip`, `.exe` | x64 is what most PCs need |
| `aarch64-pc-windows-msvc` | `mwri-drop-windows-arm64.zip`, `.exe` | cross-built |
| `universal-apple-darwin` | `mwri-drop-universal-apple-darwin.tar.gz` | `lipo` of arm64 + x86_64 |
| `x86_64-unknown-linux-musl` | `mwri-drop-x86_64-unknown-linux-musl.tar.gz` | static; runs on any distro |
| `aarch64-unknown-linux-musl` | `mwri-drop-aarch64-unknown-linux-musl.tar.gz` | static |
| Android | `.apk` / `.aab` | signed only if a keystore secret exists |

The Windows assets are named after the architecture, not the Rust target
triple: on a download page `windows-x64` is unambiguous and
`x86_64-pc-windows-msvc` is not. The target triple stays in the artifact name
and in the job name, where it is for us and not for the user.

### Windows: the CRT is statically linked

`.cargo/config.toml` sets `-C target-feature=+crt-static` for both
`windows-msvc` targets, so the `.exe` does not import `VCRUNTIME140.dll` and
runs on a machine with no Visual C++ 2015-2022 redistributable. Nothing has to
be installed by the user.

That flag cannot be exercised on a Linux or MinGW host, so it is verified
**after** a release build, on the artifact itself:

```bash
# dumpbin (VS developer prompt) or llvm-objdump would do as well
objdump -p mwri-drop-windows-x64.exe | grep -i -E 'vcruntime|msvcp'   # expect nothing
```

An import of `VCRUNTIME140.dll` here means the loader fails with `0xC0000135`
on a clean machine — i.e. the program never starts — so treat a hit as a
release blocker, not a warning.

## Signing

Signing happens **only** when credentials are supplied as repository secrets.
Nothing is signed by default, and no certificate, keystore or password is ever
committed.

### macOS (signing and notarization)

| Secret | Contents |
| --- | --- |
| `MACOS_CERT_P12` | base64 of the Developer ID `.p12` |
| `MACOS_SIGN_IDENTITY` | e.g. `Developer ID Application: Your Name (TEAMID)` |

Without these the workflow still **ad-hoc signs** the `lipo` output
(`codesign --force --sign - --timestamp=none`, then `codesign --verify`). A
universal binary is signed as a whole, so both slices end up with a signature
instead of one signed slice and one bare Mach-O. Ad-hoc is not trusted by
Gatekeeper and there is no notarization ticket, so the first launch is still
blocked: the release notes tell the user to clear the quarantine bit
(`xattr -d com.apple.quarantine ./mwri-drop`) and then use System Settings →
Privacy & Security → *Open Anyway*.

With a real certificate the workflow should also submit the result to
`notarytool` and staple the ticket; that half is not wired up, because it
cannot be tested without the credentials.

### Android

| Secret | Contents |
| --- | --- |
| `ANDROID_KEYSTORE_BASE64` | base64 of the `.jks` |
| `ANDROID_KEYSTORE_PASSWORD` | keystore password |
| `ANDROID_KEY_ALIAS` | key alias |
| `ANDROID_KEY_PASSWORD` | key password |

If `ANDROID_KEYSTORE_BASE64` is absent the workflow produces a **debug-signed
APK** and the release notes say so. A debug-signed build is not suitable for
distribution and cannot be updated by a release-signed build later without an
uninstall.

## What the release notes say

The workflow body states plainly:

* which commit the release was cut from, and that
  `docs/TEST_MATRIX.md` in that commit records exactly which cells are verified
  by automation and which still need a physical device;
* whether the Android artifact is debug-signed.

## Never do this

* Commit a keystore, `.p12`, `.pem`, or any password. `.gitignore` blocks the
  common extensions, but the rule is: secrets go in Actions secrets, nowhere
  else.
* Publish from an unverified commit. If CI has not actually executed, the
  artifacts are untested, and the test matrix will not say so.

## A note on CI not executing

GitHub Actions can report a run whose jobs "completed" without executing a
single step. That is not a pass. The signature is jobs with an empty step list
and job logs returning 404. When that happens the usual causes are exhausted
Actions minutes on a private repository, or runner availability. Until it is
resolved, treat the local verification (`cargo test --workspace`, `cargo
clippy -- -D warnings`, `cargo fmt --check`) as the gate, and do not publish.
