plugins {
    alias(libs.plugins.android.library)
}

android {
    namespace = "org.wisesip"
    compileSdk = 37

    defaultConfig {
        minSdk = 26
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
        // The JNI library finds its callbacks by name: an app that shrinks must keep them.
        consumerProguardFiles("consumer-rules.pro")
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    api(libs.kotlinx.coroutines.core)

    // The camera: ImageAnalysis pictures (CameraCapture); the lifecycle comes with camera-lifecycle.
    implementation("androidx.camera:camera-core:1.6.2")
    implementation("androidx.camera:camera-camera2:1.6.2")
    implementation("androidx.camera:camera-lifecycle:1.6.2")
    implementation("androidx.lifecycle:lifecycle-runtime:2.10.0")

    testImplementation(libs.junit)
    testImplementation(libs.kotlinx.coroutines.test)
    // The conformance runner reads the scenarios as a JSON tree (no compiler plugin needed).
    testImplementation("org.jetbrains.kotlinx:kotlinx-serialization-json:1.13.0")

    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("androidx.test:rules:1.5.0")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
}

// The unit tests run on this machine's JVM against the host build of the JNI library
// (scripts/build-android-core.sh writes it to target/release).
val repoRoot = rootProject.projectDir.resolve("../..").canonicalFile

val r8Jar = File(
    Class.forName("com.android.tools.r8.R8", false, com.android.build.gradle.LibraryPlugin::class.java.classLoader)
        .protectionDomain.codeSource.location.toURI(),
)

tasks.withType<Test>().configureEach {
    // Never up to date: every run really runs, against whatever library and server are there now.
    outputs.upToDateWhen { false }
    systemProperty("java.library.path", repoRoot.resolve("target/release").path)
    systemProperty("wisesip.repo.root", repoRoot.path)
    // The R8 of this build's Android plugin, which is what an app built with it shrinks with (FreshJvmTest).
    systemProperty("wisesip.r8.jar", r8Jar.path)
    jvmArgs("--enable-native-access=ALL-UNNAMED")
    for (name in listOf("WISESIP_TEST_SERVER", "WISESIP_TEST_SERVER_KIND", "WISESIP_TEST_USERS", "WISESIP_CA_FILE")) {
        System.getenv(name)?.let { environment(name, it) }
    }
    testLogging {
        events("passed", "failed", "skipped")
        showStandardStreams = true
        exceptionFormat = org.gradle.api.tasks.testing.logging.TestExceptionFormat.FULL
    }
}
