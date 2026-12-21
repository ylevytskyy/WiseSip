plugins {
    alias(libs.plugins.android.library)
    // Declared with its version in settings.gradle.kts (pluginManagement); the Kotlin Gradle plugin itself comes from the root build.
    id("org.jetbrains.kotlin.plugin.compose")
}

android {
    namespace = "org.wisesip.ui"
    compileSdk = 37

    defaultConfig {
        minSdk = 26
        testInstrumentationRunner = "androidx.test.runner.AndroidJUnitRunner"
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

// :wisesip keeps the state of its camera internal, as it has Android and CameraX types; LocalPreviewView reaches it as a
// friend module (the way :wisesip-telecom reaches the audio route): the main compilation against the classes of the same variant.
fun wisesipClasses(variant: String) = project(":wisesip").layout.buildDirectory
    .file("intermediates/compile_library_classes_jar/${variant.lowercase()}/bundleLibCompileToJar$variant/classes.jar")

tasks.configureEach {
    val variant = when (name) {
        "compileDebugKotlin" -> "Debug"
        "compileReleaseKotlin" -> "Release"
        else -> return@configureEach
    }
    (this as org.jetbrains.kotlin.gradle.tasks.KotlinCompile).friendPaths.from(wisesipClasses(variant))
}

dependencies {
    api(project(":wisesip"))

    val compose = platform("androidx.compose:compose-bom:2026.09.00")
    implementation(compose)
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")
    implementation("androidx.compose.material:material-icons-extended")

    // The preview of the phone's own camera (LocalPreviewView): the same CameraX version as :wisesip.
    implementation("androidx.camera:camera-core:1.6.2")
    implementation("androidx.camera:camera-lifecycle:1.6.2")
    implementation("androidx.camera:camera-view:1.6.2")

    androidTestImplementation(compose)
    androidTestImplementation("androidx.compose.ui:ui-test-junit4")
    androidTestImplementation("androidx.test:runner:1.7.0")
    androidTestImplementation("androidx.test:rules:1.5.0")
    androidTestImplementation("androidx.test.ext:junit:1.3.0")
    // Espresso 3.5 (what Compose's test library brings) reads InputManager.getInstance, which Android 16 no longer has.
    androidTestImplementation("androidx.test.espresso:espresso-core:3.7.0")
    debugImplementation("androidx.compose.ui:ui-test-manifest")
}
