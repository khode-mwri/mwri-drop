# Android

The phone app is a thin Compose shell over the same protocol core the desktop
CLI uses. Nothing about the wire format is reimplemented here.

## Layout

```
android/app/src/main/java/dev/mwri/mwridrop/
├── MainActivity.kt              Compose UI: receive pane, send pane, share-intent intake
├── MwriDropApp.kt               Application, notification channel
├── saf/SafSource.kt             content:// URI  ->  byte-range reader for the core
└── transfer/
    ├── TransferEngine.kt        the only place that calls into UniFFI
    ├── TransferService.kt       foreground service (dataSync), progress notification
    ├── WifiSession.kt           bindProcessToNetwork + WifiLock + MulticastLock
    └── MediaStorePublisher.kt   publish into Download/mwri-drop
```

## Sending: SAF, not filesystem paths

Files are chosen with `ActivityResultContracts.OpenMultipleDocuments`, which
returns `content://` URIs. The app reads the display name and size from the
provider (`OpenableColumns`), and streams bytes through
`ContentResolver.openFileDescriptor` + a seekable channel.

The core asks for bytes through the `SourceFileProvider` trait, so it never
needs — and never assumes — a filesystem path. A provider that reports an
unknown size is rejected with a clear message rather than being mis-sized.

## Receiving: staging, then MediaStore

The core writes into `filesDir/incoming`, because atomic rename and the
sidecar resume manifest need a real filesystem. On completion each file is
inserted into `MediaStore.Downloads` under `Download/mwri-drop` with
`IS_PENDING=1`, copied, then made visible.

The sender's relative path is preserved. `DISPLAY_NAME` must be a bare file
name — MediaProvider rejects a name containing `/` — so a received
`tree/a.txt` becomes display name `a.txt` in
`RELATIVE_PATH = Download/mwri-drop/tree`.

Consequence to be aware of: peak disk use is roughly 2x the file size for the
duration of one file. Streaming straight into MediaStore is the natural v2
improvement.

The staging copy is deleted only when **every** received file published
successfully. If one insert is refused, the staging directory is kept and the
transfer is reported as failed, naming the files that did not make it into
Downloads — the alternative would be deleting the only copy of the bytes. The
kept directory is cleared at the start of the next transfer, so it is a
last-resort recovery window, not a permanent store.

Android 8 and 9 have no `MediaStore.Downloads` collection, and the legacy
route needs `WRITE_EXTERNAL_STORAGE`, which this app deliberately does not
request. On those versions files land in the app's external files directory
and the UI says so.

## Background survival

`TransferService` is declared `foregroundServiceType="dataSync"` and calls
`startForeground` immediately, so a 10 GB transfer survives the screen turning
off.

A `dataSync` foreground service keeps the *process* alive but does not keep the
CPU awake, so a **partial wake lock** (`PowerManager.PARTIAL_WAKE_LOCK`, tag
`mwri-drop:transfer`) is held for the duration of the transfer. It is taken
with a bounded timeout of **2 hours** rather than a bare `acquire()`, so a
wedged transfer cannot hold the CPU awake indefinitely; after that the system
drops it and the transfer stalls instead of flattening the battery.

What is held, and until when:

| Held thing | Acquired | Released |
| --- | --- | --- |
| partial wake lock | when a transfer starts | `finally` of the transfer job, or `onDestroy` |
| `WIFI_MODE_FULL_HIGH_PERF` WifiLock | same | same |
| multicast lock (mDNS replies) | same | same |
| `bindProcessToNetwork(wifi)` | same | same |

Success, failure and cancellation all take the same `finally` path, so nothing
can be left behind, and `onDestroy` releases everything again defensively.

The activity can be recreated freely: the transfer lives in the service. The
service broadcasts its state transitions (`running`, `done`, `failed`,
`cancelled`) as a package-scoped broadcast that the activity receives with
`RECEIVER_NOT_EXPORTED`, which is what lets the buttons come back instead of
staying disabled for the life of the activity.

A failed transfer posts a separate, dismissible notification. That is not
decoration: stopping the foreground state removes the progress notification, so
without a second notification on its own id the user would never learn why
anything failed.

## Mobile data on

`ConnectivityManager.bindProcessToNetwork(wifiNetwork)` pins every socket the
process opens to the Wi-Fi network, so a transfer does not silently move to
cellular when mobile data is enabled. `WifiSession` requests the network with
a callback and rebinds if the network flaps.

## Permissions

| Permission | Why |
| --- | --- |
| `INTERNET` | the transfer itself |
| `ACCESS_NETWORK_STATE` | choose and bind the Wi-Fi network |
| `ACCESS_WIFI_STATE`, `CHANGE_WIFI_STATE` | WifiLock |
| `CHANGE_WIFI_MULTICAST_STATE` | receive mDNS replies |
| `POST_NOTIFICATIONS` | progress notification (Android 13+) |
| `FOREGROUND_SERVICE`, `FOREGROUND_SERVICE_DATA_SYNC` | keep the transfer alive |
| `WAKE_LOCK` | partial wake lock for the duration of a transfer, bounded to 2 hours |

Not requested: `READ_EXTERNAL_STORAGE`, `WRITE_EXTERNAL_STORAGE`.

`android.hardware.wifi` is declared `required="false"`: refusing to install on a
device that does not advertise Wi-Fi (some tablets, Windows Subsystem for
Android) reads as "the app will not open", while installing and showing "not
connected to Wi-Fi" is the honest failure mode.

## Supported ABIs

Only 64-bit devices are supported: `arm64-v8a` and `x86_64`. The Rust core is
not built for `armeabi-v7a`/`x86`, so installing on a 32-bit-only device fails
with `INSTALL_FAILED_NO_MATCHING_ABIS`. That failure is expected, not a
packaging bug — adding 32-bit ABIs without building the core for them would only
turn it into a crash on first FFI call.

## Lint

`:app:lintDebug` runs with `abortOnError = true`, so lint failures break the
build. One exception is scoped in `android/app/lint.xml` and only one:

```xml
<issue id="NewApi">
    <ignore path="**/uniffi/**" />
</issue>
```

The generated bindings reference `java.lang.ref.Cleaner` (API 33) but already
guard it with `Class.forName` and fall back to a JNA cleaner, which lint cannot
see through reflection. Disabling `NewApi` project-wide would also have hidden
a real bug in our own code — `MediaStore.Downloads` is API 29+ and minSdk is
26, and that one genuinely was unguarded until it was annotated. Scoping the
exception keeps the check useful.

## Building

```bash
# 1. Rust for both ABIs
cargo ndk -t arm64-v8a -t x86_64 -o android/app/src/main/jniLibs \
  build --release -p mwri_drop_ffi

# 2. Kotlin bindings - only needed when the FFI surface changes.
#    The generated file is committed, so a normal build skips this.
./tools/gen_android_bindings.sh

# 3. The app
cd android && ./gradlew :app:assembleDebug
```

CI runs steps 1 and 3 on every push and re-runs step 2 into a temporary
directory to diff against the committed copy, so the two cannot drift.

### Two build settings the FFI cannot do without

`DropClient::send` and `::receive` are `async`, and their bodies call Tokio
(`tokio::spawn`, `tokio::time::sleep`, `TcpListener::bind`). UniFFI has to enter
a runtime context before polling such a future, so both of these are load
requirements, not preferences:

* `crates/mwri_drop_ffi/Cargo.toml` enables uniffi's `tokio` feature, and the
  export attribute says which runtime to use:
  `#[uniffi::export(async_runtime = "tokio")]`. Without them the first Tokio
  call panics with "there is no reactor running".
* the workspace release profile must stay `panic = "unwind"`. UniFFI wraps
  every exported call in `catch_unwind`, which is how a Rust panic becomes a
  `FfiException` in Kotlin. With `panic = "abort"` the panic is a `SIGABRT`
  that kills the app process, so `TransferService`'s `catch` never runs and the
  user sees the app disappear instead of an error message.

### Why the bindings are committed

`uniffi-bindgen` failed in three different silent ways while this was being
built, the worst being *exiting 0 while writing no files* — which surfaced only
as "every core symbol is an ERROR CLASS" in Kotlin, with no error anywhere.
Two specifics worth remembering:

* it does not create its `--out-dir`;
* it defaults to resolving the whole dependency graph through `cargo metadata`,
  which fails without a warm registry — `--metadata-no-deps` avoids that;
* pointing `--library` at an **aarch64 Android `.so` produces no bindings and
  exits 0**. Library mode reads component metadata out of the artifact, and
  silently finds nothing in the cross-compiled one. Use the host cdylib.

A generated file that only changes when the FFI surface changes does not need
to be produced on every CI run, so it is checked in and verified for drift.
