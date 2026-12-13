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

Consequence to be aware of: peak disk use is roughly 2x the file size for the
duration of one file. Streaming straight into MediaStore is the natural v2
improvement.

Android 8 and 9 have no `MediaStore.Downloads` collection, and the legacy
route needs `WRITE_EXTERNAL_STORAGE`, which this app deliberately does not
request. On those versions files land in the app's external files directory
and the UI says so.

## Background survival

`TransferService` is declared `foregroundServiceType="dataSync"` and calls
`startForeground` immediately, so a 10 GB transfer survives the screen turning
off. It holds a `WIFI_MODE_FULL_HIGH_PERF` WifiLock and a multicast lock for
the duration, released in a `finally` — success, failure and cancellation all
release it.

The activity can be recreated freely: the transfer lives in the service.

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
| `WAKE_LOCK` | held by the foreground service |

Not requested: `READ_EXTERNAL_STORAGE`, `WRITE_EXTERNAL_STORAGE`.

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
