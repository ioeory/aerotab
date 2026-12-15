-keepattributes Signature,InnerClasses,EnclosingMethod
-keep class kotlinx.serialization.** { *; }
-keep class com.aerotab.mobile.nav.** { *; }

# JNA / UniFFI native FFI bridge (Android has no java.awt)
-dontwarn java.awt.**
-keep class com.sun.jna.** { *; }
-keep class * implements com.sun.jna.** { *; }
-keep class uniffi.** { *; }
