plugins {
    id("com.android.application")
    id("org.jetbrains.kotlin.android")
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "dev.mwri.mwridrop"
    compileSdk = 35

    defaultConfig {
        applicationId = "dev.mwri.mwridrop"
        // Android 8.0. Below this, the foreground-service and MediaStore
        // behaviour this app relies on does not exist.
        minSdk = 26
        targetSdk = 35
        versionCode = 1
        versionName = "0.1.0"

        ndk {
            // 64-bit only: arm64 for devices, x86_64 for the emulator.
            abiFilters += listOf("arm64-v8a", "x86_64")
        }
    }

    buildTypes {
        release {
            isMinifyEnabled = true
            proguardFiles(
                getDefaultProguardFile("proguard-android-optimize.txt"),
                "proguard-rules.pro",
            )
        }
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }

    kotlinOptions {
        jvmTarget = "17"
    }

    buildFeatures {
        compose = true
    }

    packaging {
        // The UniFFI-generated library ships per-ABI .so files built by cargo-ndk.
        jniLibs {
            useLegacyPackaging = false
        }
    }

    lint {
        warningsAsErrors = false
        abortOnError = true
        // Scoped rules live in lint.xml; see the comment there for why the
        // generated bindings get a NewApi exception and our own code does not.
        lintConfig = file("lint.xml")
    }

    testOptions {
        unitTests.isReturnDefaultValues = true
        unitTests.all {
            // The protocol conformance test drives the real Rust decoder through
            // JNA. A JVM unit test cannot load the Android .so, so it needs a
            // host build of the same cdylib; CI points this at target/debug.
            // Without it the test is skipped with a reason rather than passing
            // vacuously.
            System.getenv("MWRI_DROP_NATIVE_DIR")?.takeIf { it.isNotBlank() }?.let { dir ->
                it.systemProperty("jna.library.path", dir)
            }
        }
    }
}

dependencies {
    implementation("androidx.core:core-ktx:1.13.1")
    implementation("androidx.lifecycle:lifecycle-runtime-ktx:2.8.7")
    implementation("androidx.lifecycle:lifecycle-viewmodel-compose:2.8.7")
    implementation("androidx.lifecycle:lifecycle-service:2.8.7")
    implementation("androidx.activity:activity-compose:1.9.3")

    implementation(platform("androidx.compose:compose-bom:2024.10.01"))
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.ui:ui-tooling-preview")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")

    // UniFFI runtime: the generated bindings depend on it.
    implementation("net.java.dev.jna:jna:5.14.0@aar")

    // UniFFI generates `suspend fun` for the async FFI functions, so the
    // generated file needs coroutines to compile at all. Without this the
    // whole binding file fails and every core symbol becomes an error type.
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-core:1.9.0")
    implementation("org.jetbrains.kotlinx:kotlinx-coroutines-android:1.9.0")

    debugImplementation("androidx.compose.ui:ui-tooling")

    testImplementation("junit:junit:4.13.2")
    testImplementation("org.jetbrains.kotlin:kotlin-test-junit:2.0.21")
    testImplementation("org.jetbrains.kotlinx:kotlinx-coroutines-test:1.9.0")
    // The @aar JNA artifact is for Android packaging; JVM unit tests need the
    // plain jar, or JNA cannot resolve at all and every binding call throws.
    testImplementation("net.java.dev.jna:jna:5.14.0")
}
