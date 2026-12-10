# Picked up by the generated release build type, which applies every *.pro
# file in app/. Copied here from src-mobile/android/app/.

# The QR scanner (tauri-plugin-barcode-scanner) uses Google's ML Kit, and a
# release build crashed as soon as the camera opened: R8 had removed or
# rewritten ML Kit classes that are only reached by reflection, and a
# constructor in mlkit_vision_common then got null where it needs an object.
# The plugin declares a consumer-rules.pro that would carry rules like
# these, but ships none (the generated gradle.properties tolerates the
# missing file), and its ML Kit version predates R8's current defaults.
-keep class com.google.mlkit.** { *; }
-keep class com.google.android.gms.internal.mlkit_common.** { *; }
-keep class com.google.android.gms.internal.mlkit_vision_common.** { *; }
-keep class com.google.android.gms.internal.mlkit_vision_barcode.** { *; }

# rustls-platform-verifier's Kotlin half is only ever called from Rust
# through JNI, which R8 cannot see: without this rule a release build strips
# it as dead code and the first relay connection fails. From the crate's
# README. `scripts/android.sh verify` checks the class is in the APK.
-keep, includedescriptorclasses class org.rustls.platformverifier.** { *; }
