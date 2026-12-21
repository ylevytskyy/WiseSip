plugins {
    alias(libs.plugins.android.library)
}

android {
    namespace = "org.wisesip.push"
    compileSdk = 37

    defaultConfig {
        minSdk = 26
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    // The test app targets the newest platform, as the one of :wisesip-telecom: notifications are a runtime permission there.
    testOptions {
        targetSdk = 36
        // android.util.Log in code the JVM tests reach answers nothing instead of throwing.
        unitTests.isReturnDefaultValues = true
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// :wisesip keeps its Phone constructor and CoreBridge internal; the unit tests reach them as a friend module (the way
// :wisesip-telecom reaches :wisesip): the unit-test compilation (a Phone on a fake Core) against the classes of the same variant.
fun friendClasses(module: String, variant: String) = project(module).layout.buildDirectory
    .file("intermediates/compile_library_classes_jar/${variant.lowercase()}/bundleLibCompileToJar$variant/classes.jar")

tasks.configureEach {
    val variant = when (name) {
        "compileDebugUnitTestKotlin" -> "Debug"
        "compileReleaseUnitTestKotlin" -> "Release"
        else -> return@configureEach
    }
    (this as org.jetbrains.kotlin.gradle.tasks.KotlinCompile).friendPaths.from(friendClasses(":wisesip", variant))
}

// The emulator test reaches the gateway and the stage's webhook over plain HTTP at 10.0.2.2 (the emulator's name for the host),
// which Android refuses an app by default. Only the test app is allowed that, for that one address: its manifest and network
// security configuration are written here, into the build directory (a customer's debug build adds its own for 10.0.2.2).
val testManifestDir = layout.buildDirectory.dir("generated/wisesip-test-manifest").get().asFile
testManifestDir.resolve("res/xml").mkdirs()
testManifestDir.resolve("AndroidManifest.xml").writeText(
    """<?xml version="1.0" encoding="utf-8"?>
<manifest xmlns:android="http://schemas.android.com/apk/res/android">
    <application android:networkSecurityConfig="@xml/wisesip_test_network" />
</manifest>
""",
)
testManifestDir.resolve("res/xml/wisesip_test_network.xml").writeText(
    """<?xml version="1.0" encoding="utf-8"?>
<network-security-config>
    <domain-config cleartextTrafficPermitted="true">
        <domain includeSubdomains="false">10.0.2.2</domain>
    </domain-config>
</network-security-config>
""",
)
android.sourceSets.getByName("androidTest") {
    manifest.srcFile(testManifestDir.resolve("AndroidManifest.xml"))
    res.srcDir(testManifestDir.resolve("res"))
}

dependencies {
    api(project(":wisesip"))
    api(project(":wisesip-telecom"))
    // FirebaseMessagingService and the token (the app adds its own google-services.json).
    implementation("com.google.firebase:firebase-messaging:26.0.2")
    // ProcessLifecycleOwner: the app's process in the foreground or the background; the version of lifecycle-runtime in :wisesip.
    implementation("androidx.lifecycle:lifecycle-process:2.10.0")
    // NotificationCompat for the "connecting call" notification: the version :wisesip-telecom already uses.
    implementation("androidx.core:core:1.16.0")

    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)
    // org.json is a stub on the JVM (android.jar throws); the real one for the tests of the gateway client and the store's JSON.
    testImplementation("org.json:json:20260814")

    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("androidx.test:rules:1.5.0")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
}

// The unit tests run on this machine's JVM; the Phone they build never reaches the JNI library (a fake Core stands in).
tasks.withType<Test>().configureEach {
    outputs.upToDateWhen { false }
    testLogging {
        events("passed", "failed", "skipped")
        showStandardStreams = true
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
