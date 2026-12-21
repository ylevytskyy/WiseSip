# WiseSip Android Sample

Standalone Jetpack Compose SIP phone sample consuming the WiseSip Android SDK (`org.wisesip:wisesip`, `wisesip-ui`, `wisesip-telecom`, `wisesip-push`).

## Prerequisites

1. Android SDK (`ANDROID_HOME`) with platform 37 and JDK 17+.
2. Build the Rust JNI libraries once from the repository root:

```bash
scripts/build-android-core.sh
```

## Build & Run

Open this directory (`platforms/android/sample`) directly in Android Studio and press **Run**, or build from the command line:

```bash
cd platforms/android/sample
./gradlew assembleDebug
```

The debug APK is written to `build/outputs/apk/debug/sample-debug.apk`.

To install and launch on an attached emulator or device with SIP launch extras:

```bash
# from the repository root
scripts/run-android-quickstart.sh user=1045 password=test1045 server=10.0.2.2 port=5070 synthetic=true auto_call=9001 no_telecom=true
```

## SDK Resolution

- **Inside this repo (default):** `settings.gradle.kts` includes `..` as a Gradle composite build (`includeBuild("..")`), substituting `org.wisesip:wisesip*` automatically.
- **Maven / copied out of the repo:** First publish the SDK once (from the repository root: `scripts/build-android-core.sh`, then `cd platforms/android && ./gradlew publishToMavenLocal`; the AAR contains `libwisesip.so` only if `build-android-core.sh` ran first). Then `./gradlew -Pwisesip.useMaven=true assembleDebug` builds against `~/.m2` even inside the repo, and a copy of this directory elsewhere (`cp -R platforms/android/sample ~/my-app`) builds with plain `./gradlew assembleDebug`. If `..` does not contain the SDK or you pass `-Pwisesip.useMaven=true`, Gradle resolves `org.wisesip:wisesip*` from `mavenLocal()` / configured repositories (override version with `-Pwisesip.version=X.Y.Z`).

## Push Notifications (Optional)

Drop your Firebase `google-services.json` into this directory (`platforms/android/sample/google-services.json`) to enable the Google Services plugin and `PushCalls`. Without it, the app builds and runs with push disabled.
