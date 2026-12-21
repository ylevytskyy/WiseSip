buildscript {
    // AGP's built-in Kotlin ships KGP 2.2.10; this puts the newest stable one in its place.
    repositories {
        mavenCentral()
    }
    dependencies {
        classpath(libs.kotlin.gradle.plugin)
    }
}

plugins {
    alias(libs.plugins.android.library) apply false
}

subprojects {
    group = "org.wisesip"
    version = "0.0.0"

    // Every library module publishes its release AAR (./gradlew publishToMavenLocal): org.wisesip:<module>:0.0.0.
    pluginManager.withPlugin("com.android.library") {
        apply(plugin = "maven-publish")
        extensions.getByType(com.android.build.api.dsl.LibraryExtension::class.java).publishing {
            singleVariant("release")
        }
        afterEvaluate {
            extensions.getByType(PublishingExtension::class.java).publications {
                create("release", MavenPublication::class.java) {
                    from(components["release"])
                    artifactId = project.name
                }
            }
        }
    }
}
