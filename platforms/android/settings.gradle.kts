pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
    plugins {
        // The Compose compiler, in step with the Kotlin of gradle/libs.versions.toml.
        id("org.jetbrains.kotlin.plugin.compose") version "2.4.21"
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
    }
}

rootProject.name = "wisesip-android"

include(":wisesip")
include(":wisesip-ui")
include(":wisesip-telecom")
include(":wisesip-push")
