package org.wisesip.internal

import java.io.File
import java.util.concurrent.TimeUnit
import java.util.zip.ZipEntry
import java.util.zip.ZipOutputStream
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.rules.TemporaryFolder
import org.wisesip.Phone
import org.wisesip.TestServer

/** Classes and libraries that only a new JVM can load: the SDK after R8, and a library that is not complete. */
class FreshJvmTest {
    @get:Rule
    val folder = TemporaryFolder()

    private val root = File(System.getProperty("wisesip.repo.root"))
    private val libraries = File(System.getProperty("java.library.path"))
    private val classPath = System.getProperty("java.class.path").split(File.pathSeparator).map(::File).filter { it.exists() }
    private val sdk = placeOf(Phone::class.java)
    private val tests = placeOf(FreshJvmTest::class.java)

    private fun placeOf(type: Class<*>) = File(type.protectionDomain.codeSource.location.toURI())

    /** Runs java with [arguments]; its output, stderr included. */
    private fun java(vararg arguments: String): String {
        val output = folder.newFile()
        val process = ProcessBuilder(File(System.getProperty("java.home"), "bin/java").path, *arguments)
            .redirectErrorStream(true).redirectOutput(output).start()
        if (!process.waitFor(60, TimeUnit.SECONDS)) {
            process.destroyForcibly().waitFor()
            throw AssertionError("the JVM did not end: ${output.readText().takeLast(2_000)}")
        }
        assertEquals("exit code; output:\n${output.readText().takeLast(4_000)}", 0, process.exitValue())
        return output.readText()
    }

    private fun paths(files: List<File>) = files.joinToString(File.pathSeparator) { it.path }

    private fun results(output: String) = output.lines().filter { it.startsWith("RESULT ") }
        .associate { it.removePrefix("RESULT ").substringBefore('=') to it.substringAfter('=') }

    /** The class files under [from] (a directory or a jar) whose path [keep] takes, as one jar: R8 reads no directories. */
    private fun jarOf(from: File, keep: (String) -> Boolean): File {
        val jar = folder.newFile("${from.name.hashCode()}-${System.nanoTime()}.jar")
        ZipOutputStream(jar.outputStream()).use { out ->
            fun put(name: String, bytes: ByteArray) {
                if (!name.endsWith(".class") || !keep(name)) return
                out.putNextEntry(ZipEntry(name))
                out.write(bytes)
                out.closeEntry()
            }
            if (from.isDirectory) {
                from.walk().filter { it.isFile }.forEach { put(it.relativeTo(from).invariantSeparatorsPath, it.readBytes()) }
            } else {
                java.util.zip.ZipFile(from).use { zip ->
                    for (entry in zip.entries()) put(entry.name, zip.getInputStream(entry).use { it.readBytes() })
                }
            }
        }
        return jar
    }

    /**
     * What an app that shrinks gets: the SDK's classes after R8 (full mode, obfuscated) with the shipped
     * `consumer-rules.pro` and nothing more than the app's own entry point, on the real library.
     */
    @Test
    fun everythingTheLibraryFindsByNameIsFoundInAnAppThatR8HasShrunk() {
        val rules = File(root, "platforms/android/wisesip/consumer-rules.pro")
        val app = folder.newFile("app.pro").apply {
            writeText("-keep class org.wisesip.shrunk.ShrunkAppKt { public static void main(java.lang.String[]); }\n-dontwarn **\n")
        }
        val others = classPath.filter { it != sdk && it != tests }
        val shrunk = File(folder.root, "shrunk.jar")
        val mapping = File(folder.root, "mapping.txt")
        java(
            "-cp", System.getProperty("wisesip.r8.jar"), "com.android.tools.r8.R8", "--release", "--classfile",
            "--output", shrunk.path, "--pg-conf", rules.path, "--pg-conf", app.path, "--pg-map-output", mapping.path,
            "--lib", System.getProperty("java.home"),
            *others.filter { it.name.endsWith(".jar") }.flatMap { listOf("--classpath", it.path) }.toTypedArray(),
            jarOf(sdk) { true }.path, jarOf(tests) { it.startsWith("org/wisesip/shrunk/ShrunkApp") }.path,
        )
        assertTrue("R8 renamed nothing: this shows nothing", "org.wisesip.Accounts -> org.wisesip.Accounts:" !in mapping.readText())

        val output = java(
            "--enable-native-access=ALL-UNNAMED", "-Djava.library.path=${libraries.path}",
            "-cp", paths(listOf(shrunk) + others), "org.wisesip.shrunk.ShrunkAppKt",
            TestServer.host, TestServer.port.toString(),
            "${TestServer.a.name}:${TestServer.a.password}", "${TestServer.b.name}:${TestServer.b.password}",
        )
        val said = output.lines().filter { it.startsWith("wisesip:") }.distinct().take(5)
        val wanted = mapOf(
            "refused" to "InvalidArgument", "registered" to "true", "message" to "true", "e2e" to "true", "connected" to "true",
            "phoneAudio" to "true",
            "pictures" to "true", "bridgeAudio" to "true", "modes" to "Private",
        )
        assertEquals("the library said $said", wanted, results(output))
        assertEquals("what the library could not do", emptyList<String>(), said)
    }

    /** Another library under the name of the SDK's: it loads, and has none of the functions. */
    @Test
    fun aLibraryThatLacksFunctionsIsRefusedWhenTheSdkLoadsIt() {
        val name = System.mapLibraryName("wisesip_jni")
        val other = File(System.getProperty("java.home"), "lib").listFiles()!!.first { it.name == System.mapLibraryName("zip") }
        other.copyTo(File(folder.root, name))
        val output = java(
            "--enable-native-access=ALL-UNNAMED", "-Djava.library.path=${folder.root.path}",
            "-cp", paths(classPath), "org.wisesip.shrunk.LoadOnlyKt",
        )
        val load = results(output)["load"] ?: "no result: $output"
        assertTrue(load, load.startsWith("java.lang.UnsatisfiedLinkError: libwisesip_jni is not of the same release"))
        for (function in Native.probes().keys) assertTrue("$function is not named: $load", function in load)
    }
}
