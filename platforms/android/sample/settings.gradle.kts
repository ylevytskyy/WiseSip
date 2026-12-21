pluginManagement {
    repositories {
        google()
        mavenCentral()
        gradlePluginPortal()
    }
}

dependencyResolutionManagement {
    repositoriesMode.set(RepositoriesMode.FAIL_ON_PROJECT_REPOS)
    repositories {
        google()
        mavenCentral()
        // The SDK (org.wisesip) only from the local Maven repository (./gradlew publishToMavenLocal in platforms/android), and from
        // nowhere else, so no public repository can shadow it.
        exclusiveContent {
            forRepository { mavenLocal() }
            filter { includeGroup("org.wisesip") }
        }
    }
}

rootProject.name = "sample"

val useMaven = providers.gradleProperty("wisesip.useMaven").orNull == "true"
val localSdkDir = file("..")
if (!useMaven && localSdkDir.resolve("settings.gradle.kts").isFile && localSdkDir.resolve("wisesip").isDirectory) {
    includeBuild(localSdkDir)
}
