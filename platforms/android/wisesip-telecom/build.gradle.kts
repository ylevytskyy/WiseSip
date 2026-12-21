plugins {
    alias(libs.plugins.android.library)
    // Declared with its version in settings.gradle.kts (pluginManagement); IncomingCallActivity hosts a Compose screen.
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "org.wisesip.telecom"
    compileSdk = 37

    defaultConfig {
        minSdk = 26
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    // The test app targets the newest platform: notifications are a runtime permission there, and the incoming-call tests deny it.
    testOptions {
        targetSdk = 36
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// :wisesip keeps its Phone constructor, CoreBridge and audio route internal; this module reaches them as a friend module:
// the main compilation (the route of Telecom goes to the audio driver) and the unit-test compilation (a Phone on a fake
// Core), each against the classes of the same variant.
fun wisesipClasses(variant: String) = project(":wisesip").layout.buildDirectory
    .file("intermediates/compile_library_classes_jar/${variant.lowercase()}/bundleLibCompileToJar$variant/classes.jar")

tasks.configureEach {
    val variant = when (name) {
        "compileDebugKotlin", "compileDebugUnitTestKotlin" -> "Debug"
        "compileReleaseKotlin", "compileReleaseUnitTestKotlin" -> "Release"
        else -> return@configureEach
    }
    (this as org.jetbrains.kotlin.gradle.tasks.KotlinCompile).friendPaths.from(wisesipClasses(variant))
}

dependencies {
    api(project(":wisesip"))
    // IncomingCallActivity hosts IncomingCallScreen.
    implementation(project(":wisesip-ui"))
    implementation(platform("androidx.compose:compose-bom:2026.09.00"))
    implementation("androidx.compose.ui:ui")
    // NotificationCompat.CallStyle and ComponentActivity: the versions core-telecom and Compose already resolve to.
    implementation("androidx.core:core:1.16.0")
    implementation("androidx.activity:activity:1.8.2")

    // The Telecom framework through Jetpack: CallsManager, CallControlScope.
    implementation("androidx.core:core-telecom:1.1.0")

    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)

    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("androidx.test:rules:1.5.0")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
}

// The unit tests run on this machine's JVM; the Phone they build never reaches the JNI library (a fake Core stands in),
// and they take no account from the environment.
tasks.withType<Test>().configureEach {
    outputs.upToDateWhen { false }
    testLogging {
        events("passed", "failed", "skipped")
        showStandardStreams = true
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
