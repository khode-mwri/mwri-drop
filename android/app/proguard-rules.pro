# UniFFI/JNA bindings are reached through JNA, so the generated classes and
# the native method names must survive shrinking.
-keep class uniffi.** { *; }
-keepclassmembers class * {
    native <methods>;
}
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }

# Keep the app's own entry points referenced only from the manifest.
-keep class dev.mwri.mwridrop.MainActivity { *; }
-keep class dev.mwri.mwridrop.MwriDropApp { *; }
-keep class dev.mwri.mwridrop.transfer.TransferService { *; }
