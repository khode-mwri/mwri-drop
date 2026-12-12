# Manual test checklist

Everything automation cannot cover: real hardware, real radios, real permission
prompts. Work top to bottom. Each step tells you what to do, what you should
see, and what counts as a failure.

Tick a box only when the **Expected** column actually happened. If it did not,
record it in [`BUGS.md`](BUGS.md) with the step number.

Legend: **[D]** = desktop (Windows / macOS / Linux), **[A]** = Android device.

---

## 0. Prepare

| # | Do this | Expect |
| --- | --- | --- |
| 0.1 | Put two devices on the **same** Wi-Fi SSID. Confirm neither is on a "guest" network. | Both report the same subnet (e.g. 192.168.1.x) |
| 0.2 | Install mwri-drop on both. On Android, install the APK from the release (or build `assembleDebug`). | App icon present, launches |
| 0.3 | Create a test file set: `test-empty.bin` (0 bytes), `test-small.txt` (1 KiB), `test-unicode-سلام.txt`, `test-4gib.bin` (see 0.4), and a folder `tree/` with 500 small files. | Files exist |
| 0.4 | Make the 4 GiB file: Windows `fsutil file createnew test-4gib.bin 4294967296`; macOS/Linux `mkfile -n 4g test-4gib.bin` or `truncate -s 4G test-4gib.bin`. | 4 GiB file present |
| 0.5 | Record independent checksums now, with a tool that is *not* mwri-drop: `sha256sum` / `shasum -a 256` / `certutil -hashfile <f> SHA256`. Keep the output. | You have a `sha256` list to compare against later |

---

## 1. Windows: firewall prompt on first run

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 1.1 | On Windows, run `mwri-drop receive --out C:\mwritest` **for the first time**. | Windows Defender Firewall dialog appears asking about network access for `mwri-drop`. | No dialog **and** the sender cannot connect |
| 1.2 | Allow access for **Private** networks only. | Dialog closes; receiver prints address + code | — |
| 1.3 | Send a file from the other device. | Transfer completes | Connection times out |
| 1.4 | If no dialog appeared: open *Windows Security → Firewall → Allow an app*, confirm `mwri-drop` is listed and ticked for Private. | Listed and enabled | Not listed ⇒ document the rule to add |

> **Note for the docs:** if 1.1 produced no prompt at all, add the exact
> `netsh advfirewall firewall add rule ...` line to the README install section.

---

## 2. Windows: destination file locked by another process

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 2.1 | Create `C:\mwritest\locked.bin` containing 100 MB. | File exists | — |
| 2.2 | Start a receive of a file **also named** `locked.bin`. Before it finishes, open the destination copy in a program that locks it (e.g. open it in an editor that holds an exclusive lock, or run `Get-Content -Wait` in another shell). | The transfer either completes by writing `locked (1).bin`, or fails with a message naming the file and saying it is busy — **never** a silent truncation | The original file is modified, or the error says only "access denied" with no file name |
| 2.3 | Retry after releasing the lock. | Transfer completes | It fails again with no new information |

---

## 3. Windows: long paths

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 3.1 | With long paths **disabled** (`HKLM\SYSTEM\CurrentControlSet\Control\FileSystem\LongPathsEnabled = 0`), send a folder nested to ~300 characters of full path. | Files arrive; names are truncated to stay under `MAX_PATH`, and the log says what was renamed | Files are dropped, or the transfer fails |
| 3.2 | Enable long paths (set to `1`, reboot), repeat 3.1. | Full names are preserved | Names are still truncated |

---

## 4. macOS: Local Network privacy prompt

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 4.1 | On macOS 13+, run `mwri-drop receive` **for the first time** in a fresh terminal. | macOS asks *"mwri-drop would like to find and connect to devices on your local network."* | No prompt **and** discovery never works |
| 4.2 | Click **Allow**. | Receiver prints address + code; sender can discover it via mDNS | — |
| 4.3 | Click **Don't Allow** instead (test on a second run or after the file appears). | Receiver still starts, prints a clear warning that discovery is unavailable, and says to use `--to` or the QR code. Manual `--to` still works. | The app crashes, or silently cannot be reached even with `--to` |
| 4.4 | Confirm the app appears in *System Settings → Privacy & Security → Local Network*. | Listed with a checkbox | Not listed ⇒ the prompt never fired |

---

## 5. macOS: Gatekeeper on an unsigned build

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 5.1 | Download the release archive, unzip, and double-click the binary (or run it). | Gatekeeper blocks it with "cannot be opened because the developer cannot be verified" | It silently runs with no warning (would mean it is not notarized but also not quarantined) |
| 5.2 | Follow the README's instructions: *System Settings → Privacy & Security → Open Anyway*, or `xattr -d com.apple.quarantine ./mwri-drop`. | The binary runs afterwards | Still blocked |

---

## 6. Android: foreground service, screen off, battery saver (10 GB)

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 6.1 | On Android, start a receive of the 10 GB file (or the sender side towards a desktop). | A persistent "Transferring…" notification appears with progress | No notification, or it disappears |
| 6.2 | Press the power button to turn the **screen off**. Leave it for the whole transfer. | Transfer continues and finishes; notification updates | Transfer stalls when the screen goes off |
| 6.3 | Repeat 6.1 with **Battery Saver** turned on. | Transfer still completes, possibly slower | Transfer is killed |
| 6.4 | During a transfer, open the app switcher and swipe the app **away from recents** (do not force-stop in settings). | Either the transfer continues via the foreground service, or it stops cleanly and can be resumed | The app crashes, or leaves a stuck notification |
| 6.5 | After completion, check the notification is gone and no wake lock remains (*Developer options → Stay awake* should be in its original state). | Cleaned up | Notification or wake lock persists |

---

## 7. Android: mobile data on, transfer must still use Wi-Fi

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 7.1 | Turn **mobile data ON** while connected to Wi-Fi. | Status bar shows both Wi-Fi and mobile icons | — |
| 7.2 | Start a transfer between Android and a desktop on the same Wi-Fi. | Transfer succeeds, and Android's mobile-data counter does **not** increase (check *Settings → Network → Data usage*) | Transfer fails, or data usage rises |
| 7.3 | Repeat with mobile data as the *preferred* network (Wi-Fi connected but "Mobile data always active" in developer options ON). | Transfer still succeeds | Sockets go out over mobile data and fail |

---

## 8. Router with AP isolation (client isolation) enabled

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 8.1 | On the router, enable **AP/client isolation** (often "Wireless Isolation" or "Guest network"). | — | — |
| 8.2 | Try to discover the receiver from the other device. | Discovery finds nothing, **and** the CLI says so clearly within ~10 s and suggests `--to` or the QR code | It hangs forever, or claims the receiver does not exist with no guidance |
| 8.3 | Try `--to <receiver-ip>:47820` directly. | Fails with a connection timeout naming the address, not a panic and not a hang | Hang, panic, or a misleading "pairing failed" |
| 8.4 | Turn AP isolation off, repeat 8.2. | Discovery works | — |

> This is the single most common real-world failure. The message quality in
> 8.2/8.3 matters more than the failure itself.

---

## 9. Real Wi-Fi throughput, every platform pair

Run each cell between two **physical** devices on the same Wi-Fi, 5 GHz if
available, with nothing else saturating the link.

For each pair, in both directions:

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 9.x | `mwri-drop receive --out <dir> --yes` on the receiver; `mwri-drop send test-10gb.bin --to <addr>` on the sender. Note the reported MB/s. | Completes; sha256 matches step 0.5 | Hash mismatch, stall, or < 5 MB/s on 5 GHz (worth investigating) |

Record the result in `docs/TEST_MATRIX.md` and `docs/BENCHMARKS.md`:

| Sender ↓ / Receiver → | Windows | macOS | Linux | Android |
| --- | --- | --- | --- | --- |
| Windows | | | | |
| macOS | | | | |
| Linux | | | | |
| Android | | | | |

Also try **8 streams** (`--streams 8`) for each pair and note whether it helps;
the default stream count should be justified by these numbers.

---

## 10. Interrupted network mid-transfer

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 10.1 | Start a 10 GB transfer. At about 40%, turn the receiver's Wi-Fi **off**, wait 10 s, turn it back on. | Sender reports a clean, resumable error (timeout / connection closed), not a hang and not a panic | Hang beyond the timeout, or a panic |
| 10.2 | Re-run the same send command. | Transfer resumes; total time is clearly shorter than a full restart; final sha256 matches | Restarts from byte zero (check the "resumed from" output), or the hash mismatches |
| 10.3 | Verify no `.mwridrop-partial` or `.mwridrop-manifest.json` remains after success. | None remain | Leftovers present |

---

## 11. Full-disk and read-only destinations

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 11.1 | Send a file larger than the receiver's free space. | Receiver refuses **before** transferring, naming the shortfall | Starts transferring and fails at 100% |
| 11.2 | Make the destination directory read-only, then receive. | Clear "permission denied" naming the directory | Silent failure or a misleading "unsafe path" error |
| 11.3 | Point `--out` at a FAT32 USB stick and send a 5 GiB file. | Refused up front with a reason mentioning the 4 GiB limit | Transfers until it fails |

---

## 12. Names that the receiving OS cannot represent

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 12.1 | From Linux, send a folder containing `CON`, `aux.txt`, `a:b?c*d.txt`, `trailing. ` (dot+space), and both `File.txt` and `file.txt`. Receive on **Windows**. | Every file arrives. Illegal names are renamed visibly (`_CON`, `a_b_c_d.txt`, trailing dot/space trimmed). `File.txt` and `file (1).txt` coexist. The log lists each rename and why. | Any file is **dropped**, or one overwrites the other |
| 12.2 | Repeat, receiving on **macOS**, with both `café.txt` (NFC) and `cafe\u0301.txt` (NFD). | Both arrive as distinct files; neither overwrites the other | One file vanishes |
| 12.3 | Send a file with an emoji and RTL name (e.g. `گزارش-📊-نهایی.txt`). | Name preserved exactly on all three desktops | Mojibake or rejection |

---

## 13. Pairing must actually gate access

| # | Do this | Expect | Fail if |
| --- | --- | --- | --- |
| 13.1 | Start a receiver. From a third device (not the intended sender), try to send with a **wrong** code. | Receiver rejects it, logs a failed attempt, and the sender sees a clear "pairing rejected" | The file arrives; or the receiver dies and is unusable |
| 13.2 | After one wrong attempt, try the **right** code from the intended sender. | Succeeds (one failure must not lock out the legitimate user, given the process is still running) | Locked out permanently with no way forward |
| 13.3 | Confirm the code never appears in any log file, at any `RUST_LOG` level. | Never present | Present at any level |

---

## 14. Sign-off

| # | Do this | Expect |
| --- | --- | --- |
| 14.1 | Every box above is ticked or has a BUGS.md entry. | — |
| 14.2 | `docs/TEST_MATRIX.md` has no cell marked `pass` that you did not personally observe. | — |
| 14.3 | Record hardware used (devices, router model, Wi-Fi band) next to the throughput table. | — |

Devices used: ______________________________________________

Router / Wi-Fi band: _______________________________________

Date: ______________  Tester: ____________________________
