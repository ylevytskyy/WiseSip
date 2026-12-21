# Rules every app that uses the SDK gets (R8 / ProGuard). The JNI library (libwisesip_jni) finds
# these by name, so shrinking and obfuscation must leave them as they are. FreshJvmTest shrinks the SDK with this file
# and runs it on the library: a name that the library starts to use needs a rule here and a step in ShrunkApp.kt.

# The native methods are found by the names `Java_org_wisesip_internal_Native_<method>`.
-keep class org.wisesip.internal.Native {
    native <methods>;
}

# The Core's callbacks call these methods by name and signature.
-keep interface org.wisesip.internal.NativeListener {
    <methods>;
}
-keepclassmembers class * implements org.wisesip.internal.NativeListener {
    <methods>;
}

# The same for the callbacks of a Bridge.
-keep interface org.wisesip.internal.NativeBridgeListener {
    <methods>;
}
-keepclassmembers class * implements org.wisesip.internal.NativeBridgeListener {
    <methods>;
}

# Thrown from the library with `NativeException(int status)`.
-keep class org.wisesip.internal.NativeException {
    <init>(int);
}
