buildscript {
    // AGP's built-in Kotlin ships KGP 2.2.10; this puts the newest stable one in its place.
    // The Google Services plugin turns a google-services.json into Firebase resources; applied only when the file is there.
    repositories {
        google()
        mavenCentral()
    }
    dependencies {
        classpath("org.jetbrains.kotlin:kotlin-gradle-plugin:2.4.21")
        classpath("com.google.gms:google-services:4.4.2")
    }
}

plugins {
    id("com.android.application") version "9.5.1"
    id("org.jetbrains.kotlin.plugin.compose") version "2.4.21"
}

// Without platforms/android/sample/google-services.json the sample builds and runs with push off (the gateway extra says so in the log).
if (file("google-services.json").exists()) apply(plugin = "com.google.gms.google-services")

android {
    namespace = "org.wisesip.sample"
    compileSdk = 37

    defaultConfig {
        applicationId = "org.wisesip.sample"
        minSdk = 26
        targetSdk = 36
        versionCode = 1
        versionName = "1.0"
    }

    compileOptions {
        sourceCompatibility = JavaVersion.VERSION_17
        targetCompatibility = JavaVersion.VERSION_17
    }
}

dependencies {
    val wisesipVersion = providers.gradleProperty("wisesip.version").orElse("0.0.0").get()
    implementation("org.wisesip:wisesip:$wisesipVersion")
    implementation("org.wisesip:wisesip-ui:$wisesipVersion")
    implementation("org.wisesip:wisesip-telecom:$wisesipVersion")
    implementation("org.wisesip:wisesip-push:$wisesipVersion")

    implementation(platform("androidx.compose:compose-bom:2026.09.00"))
    implementation("androidx.compose.ui:ui")
    implementation("androidx.compose.foundation:foundation")
    implementation("androidx.compose.material3:material3")
    // ComponentActivity and the permission request contract: the version :wisesip-telecom already uses.
    implementation("androidx.activity:activity:1.8.2")
}
