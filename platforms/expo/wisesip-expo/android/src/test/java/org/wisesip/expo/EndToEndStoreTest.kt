package org.wisesip.expo

import java.io.File
import java.nio.file.Files
import java.util.concurrent.CountDownLatch
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import org.junit.After
import org.junit.Assert.assertArrayEquals
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Assert.fail
import org.junit.Assume.assumeFalse
import org.junit.Test

// Tests of EndToEndStore.kt on the host JVM: ports of the iOS store tests (ios/Tests/EndToEndStoreTests.swift: the Swift Messenger's
// StateFileTests, the key cases and the store cases), with the Android Keystore replaced by a JVM AES key behind the same AES-GCM
// wrapper (the Keystore exists only on a device). Nothing here prints a key, a state blob or a text.
class EndToEndStoreTest {
    private val made = mutableListOf<File>()

    private fun tempDirectory(): File = Files.createTempDirectory("e2e-store-").toFile().also { made += it }

    @After fun cleanUp() {
        for (dir in made) {
            dir.walkTopDown().forEach { it.setReadable(true); it.setWritable(true); it.setExecutable(true) }
            dir.deleteRecursively()
        }
    }

    private fun hex(user: String) = user.toByteArray().joinToString("") { "%02x".format(it) }
    private fun stateFile(dir: File, user: String) = File(dir, hex(user) + ".state")
    private fun marker(dir: File, user: String) = File(dir, hex(user) + ".stale")
    private fun keyFile(dir: File, user: String) = File(dir, hex(user) + ".key")

    /** Root reads and deletes anything: the permission cases mean nothing then. */
    private fun assumeNotRoot() = assumeFalse(System.getProperty("user.name") == "root")

    private fun jvmKey(): SecretKey = KeyGenerator.getInstance("AES").apply { init(256) }.generateKey()

    /** The Keystore's stand-in: the real AES-GCM wrapper over a JVM key. */
    private fun wrapper(key: SecretKey = jvmKey()) = EndToEndStore.AesGcmWrapper { key }

    private fun keys(dir: File, wrapper: EndToEndStore.KeyWrapper = wrapper()) = EndToEndStore.WrappedKeys(dir, wrapper)

    private fun store(dir: File = tempDirectory(), wrapper: EndToEndStore.KeyWrapper = wrapper()) =
        EndToEndStore(dir, keys(dir, wrapper))

    private inline fun expectFailure(code: String, body: () -> Unit) {
        try {
            body()
            fail("expected $code")
        } catch (e: EndToEndStore.Failure) {
            assertEquals(code, e.code)
        }
    }

    // StateFile (port of StateFileTests, 8)

    @Test fun state_file_save_load_and_remove_round_trip() {
        val file = EndToEndStore.StateFile(tempDirectory())
        assertNull(file.load("1211"))
        assertTrue(file.save(byteArrayOf(1, 2, 3), "1211"))
        assertArrayEquals(byteArrayOf(1, 2, 3), file.load("1211"))
        assertNull(file.load("1212"))
        file.remove("1211")
        assertNull(file.load("1211"))
    }

    @Test fun state_file_that_cannot_be_read_is_not_taken_for_a_missing_one() {
        assumeNotRoot()
        val dir = tempDirectory()
        val file = EndToEndStore.StateFile(dir)
        assertTrue(file.save(byteArrayOf(1, 2, 3), "1211"))
        assertTrue(stateFile(dir, "1211").setReadable(false, false))
        try {
            file.load("1211")
            fail("an unreadable file must throw")
        } catch (_: java.io.IOException) {
        }
    }

    @Test fun state_file_write_replaces_the_blob_whole_and_leaves_no_temporary_file() {
        val dir = tempDirectory()
        val file = EndToEndStore.StateFile(dir)
        assertTrue(file.save(ByteArray(4096) { 1 }, "1211"))
        assertTrue(file.save(byteArrayOf(2), "1211"))
        assertArrayEquals(byteArrayOf(2), file.load("1211"))
        assertEquals(listOf(hex("1211") + ".state"), dir.list()!!.toList())
    }

    @Test fun state_file_hundred_concurrent_saves_leave_one_whole_blob() {
        val file = EndToEndStore.StateFile(tempDirectory())
        val blobs = (0 until 100).map { index -> ByteArray(64 * 1024) { index.toByte() } }
        val pool = Executors.newFixedThreadPool(16)
        val go = CountDownLatch(1)
        val allSaved = AtomicBoolean(true)
        val done = blobs.map { blob -> pool.submit { go.await(); if (!file.save(blob, "1211")) allSaved.set(false) } }
        go.countDown()
        done.forEach { it.get(30, TimeUnit.SECONDS) }
        pool.shutdown()
        assertTrue("every save", allSaved.get())
        val loaded = file.load("1211")
        assertNotNull(loaded)
        assertTrue("one whole blob", blobs.any { it.contentEquals(loaded) })
    }

    @Test fun state_file_save_to_a_read_only_directory_returns_false() {
        assumeNotRoot()
        val dir = tempDirectory()
        assertTrue(dir.setWritable(false, false))
        assertFalse(EndToEndStore.StateFile(dir).save(byteArrayOf(9), "1211"))
    }

    @Test fun state_file_remove_says_whether_the_file_is_gone() {
        assumeNotRoot()
        val dir = tempDirectory()
        val file = EndToEndStore.StateFile(dir)
        assertTrue("nothing there: gone", file.remove("1211"))
        assertTrue(file.save(byteArrayOf(1), "1211"))
        assertTrue(file.remove("1211"))
        assertNull(file.load("1211"))
        assertTrue(file.save(byteArrayOf(2), "1211"))
        assertTrue(dir.setWritable(false, false))
        assertFalse(file.remove("1211"))
        assertArrayEquals(byteArrayOf(2), file.load("1211"))
    }

    @Test fun state_file_user_name_cannot_escape_the_directory() {
        val parent = tempDirectory()
        val dir = File(parent, "state").apply { mkdirs() }
        val file = EndToEndStore.StateFile(dir)
        for (user in listOf("../x", "a/b", "..", "/etc/passwd", "x\u0000y")) {
            assertTrue("user $user", file.save(byteArrayOf(7), user))
            assertArrayEquals(byteArrayOf(7), file.load(user))
        }
        assertEquals(listOf("state"), parent.list()!!.toList())
        val inside = dir.list()!!.toList()
        assertEquals(5, inside.size)
        assertTrue(inside.all { !it.contains('/') && it != ".." && it != "." })
    }

    @Test fun state_file_different_users_get_different_files() {
        val file = EndToEndStore.StateFile(tempDirectory())
        assertTrue(file.save(byteArrayOf(1), "a"))
        assertTrue(file.save(byteArrayOf(2), "b"))
        assertArrayEquals(byteArrayOf(1), file.load("a"))
        assertArrayEquals(byteArrayOf(2), file.load("b"))
    }

    // Keys (the Keychain cases of SecretsTests become the wrapped-key cases: the Keystore wraps the key, a file keeps it)

    @Test fun wrapped_keys_keep_one_key_per_user_say_which_call_made_it_and_make_a_new_one_after_a_remove() {
        val keys = keys(tempDirectory())
        val first = keys.key("1221")
        assertEquals(32, first.data.size)
        assertTrue(first.isNew)
        val again = keys.key("1221")
        assertArrayEquals(first.data, again.data)
        assertFalse(again.isNew)
        keys.removeKey("1221")
        val second = keys.key("1221")
        assertEquals(32, second.data.size)
        assertTrue(second.isNew)
        assertFalse(second.data.contentEquals(first.data))
    }

    @Test fun the_key_on_disk_is_wrapped_and_named_by_the_hex_user() {
        val dir = tempDirectory()
        val made = keys(dir).key("1221")
        val onDisk = keyFile(dir, "1221").readBytes()
        assertFalse(onDisk.contentEquals(made.data))
        assertFalse("the key's bytes do not appear in the file", onDisk.toList().windowed(32).any { it == made.data.toList() })
    }

    @Test fun the_wrapper_round_trips_with_a_fresh_iv_and_refuses_a_tampered_or_foreign_blob() {
        val key = jvmKey()
        val wrapper = wrapper(key)
        val plain = ByteArray(32) { it.toByte() }
        val one = wrapper.wrap(plain)
        val two = wrapper.wrap(plain)
        assertFalse("a fresh IV each time", one.contentEquals(two))
        assertArrayEquals(plain, wrapper.unwrap(one))
        val tampered = one.copyOf().also { it[it.size - 1] = (it[it.size - 1].toInt() xor 1).toByte() }
        assertTrue(runCatching { wrapper.unwrap(tampered) }.isFailure)
        assertTrue(runCatching { wrapper(jvmKey()).unwrap(one) }.isFailure)
        assertTrue(runCatching { wrapper.unwrap(byteArrayOf(1, 2)) }.isFailure)
    }

    @Test fun a_stored_key_that_cannot_be_unwrapped_is_refused_and_kept() {
        val dir = tempDirectory()
        keys(dir).key("1221")
        val wrapped = keyFile(dir, "1221").readBytes()
        val store = EndToEndStore(dir, keys(dir, wrapper(jvmKey())))  // the wrapping key is another one now
        expectFailure("endToEndStore") { store.start("1221") }
        assertArrayEquals("kept, never replaced by a new key", wrapped, keyFile(dir, "1221").readBytes())
    }

    @Test fun a_wrapping_key_that_fails_refuses_the_start_and_makes_no_key() {
        val dir = tempDirectory()
        val broken = object : EndToEndStore.KeyWrapper {
            override fun wrap(plain: ByteArray): ByteArray = throw java.security.KeyStoreException("no keystore")
            override fun unwrap(wrapped: ByteArray): ByteArray = throw java.security.KeyStoreException("no keystore")
        }
        expectFailure("endToEndStore") { store(dir, broken).start("1221") }
        assertFalse(keyFile(dir, "1221").exists())
    }

    // EndToEndStore (the storage half of the AccountService state-file cases)

    @Test fun the_first_start_makes_a_key_and_has_no_state_and_no_notice() {
        val start = store().start("1221")
        assertEquals(32, start.key.size)
        assertNull(start.state)
        assertFalse(start.newIdentity)
    }

    @Test fun a_restart_loads_the_saved_state_with_the_same_key() {
        val dir = tempDirectory()
        val wrapper = wrapper()
        val first = store(dir, wrapper).start("1221")
        assertTrue(store(dir, wrapper).save(byteArrayOf(4, 5, 6), "1221"))
        val again = store(dir, wrapper).start("1221")
        assertArrayEquals(first.key, again.key)
        assertArrayEquals(byteArrayOf(4, 5, 6), again.state)
        assertFalse(again.newIdentity)
    }

    @Test fun a_new_key_with_a_state_file_deletes_the_file_and_is_a_new_identity() {
        val dir = tempDirectory()
        val store = store(dir)
        assertTrue(store.save(byteArrayOf(1), "1221"))  // a file whose key is gone
        val start = store.start("1221")
        assertNull(start.state)
        assertTrue(start.newIdentity)
        assertFalse(stateFile(dir, "1221").exists())
    }

    @Test fun an_unreadable_state_file_is_refused_kept_and_makes_no_key() {
        assumeNotRoot()
        val dir = tempDirectory()
        val store = store(dir)
        assertTrue(store.save(byteArrayOf(1, 2), "1221"))
        assertTrue(stateFile(dir, "1221").setReadable(false, false))
        expectFailure("stateUnreadable") { store.start("1221") }
        assertTrue("the file is kept", stateFile(dir, "1221").exists())
        assertFalse("no key was made", keyFile(dir, "1221").exists())
    }

    @Test fun a_failed_save_deletes_the_file_and_the_next_start_is_clean() {
        val dir = tempDirectory()
        val wrapper = wrapper()
        val store = store(dir, wrapper)
        val first = store.start("1221")
        assertTrue(store.save(byteArrayOf(1), "1221"))
        assertTrue("deleted", store.saveFailed("1221"))
        assertFalse(stateFile(dir, "1221").exists())
        assertFalse("no marker when the delete worked", marker(dir, "1221").exists())
        val again = store(dir, wrapper).start("1221")
        assertArrayEquals(first.key, again.key)
        assertNull(again.state)
    }

    @Test fun a_stale_marker_outlives_the_store_and_blocks_until_the_file_can_be_deleted() {
        val dir = tempDirectory()
        val wrapper = wrapper()
        val store = store(dir, wrapper)
        store.start("1221")
        // A state that cannot be deleted: a directory that is not empty stands in for it (the JVM has no immutable flag).
        val state = stateFile(dir, "1221")
        assertTrue(File(state, "pin").apply { parentFile!!.mkdirs() }.createNewFile())
        assertFalse("the delete failed", store.saveFailed("1221"))
        assertTrue("the marker is persisted", marker(dir, "1221").exists())
        val restarted = store(dir, wrapper)  // as after an app restart
        expectFailure("stateFileLocked") { restarted.start("1221") }
        assertTrue("kept while locked", state.exists())
        File(state, "pin").delete()
        val start = restarted.start("1221")
        assertNull("the lagging state is never loaded", start.state)
        assertFalse(state.exists())
        assertFalse("the marker goes with the file", marker(dir, "1221").exists())
    }

    @Test fun a_stale_user_stays_blocked_in_this_run_when_no_marker_can_be_written() {
        assumeNotRoot()
        val dir = tempDirectory()
        val store = store(dir)
        store.start("1221")
        assertTrue(store.save(byteArrayOf(1), "1221"))
        assertTrue(dir.setWritable(false, false))
        assertFalse(store.saveFailed("1221"))
        assertFalse(marker(dir, "1221").exists())
        expectFailure("stateFileLocked") { store.start("1221") }
        assertTrue(dir.setWritable(true, false))
        assertNull(store.start("1221").state)
    }

    @Test fun a_lost_keys_state_that_cannot_be_deleted_refuses_the_start_and_keeps_no_key_so_a_later_start_tries_again() {
        assumeNotRoot()
        val dir = tempDirectory()
        val keyDir = tempDirectory()  // the keys elsewhere, so only the state's directory is locked
        val keys = keys(keyDir)
        val store = EndToEndStore(dir, keys)
        assertTrue(store.save(byteArrayOf(1), "1221"))  // a file whose key is gone
        assertTrue(dir.setWritable(false, false))  // the delete fails, the read works
        expectFailure("stateFileLocked") { store.start("1221") }
        assertFalse("no key is kept", keyFile(keyDir, "1221").exists())
        // As after an app restart, the file still locked: refused again, never the old state under the key made before.
        val restarted = EndToEndStore(dir, keys)
        expectFailure("stateFileLocked") { restarted.start("1221") }
        assertTrue(dir.setWritable(true, false))
        val start = restarted.start("1221")
        assertNull(start.state)
        assertTrue("still a new identity once the file is gone", start.newIdentity)
        assertFalse(stateFile(dir, "1221").exists())
    }

    @Test fun when_the_new_key_cannot_be_removed_either_the_old_state_is_marked_stale_and_never_loaded() {
        assumeNotRoot()
        val dir = tempDirectory()
        val inner = keys(tempDirectory())
        val keys = object : EndToEndStore.Keys {
            override fun key(user: String) = inner.key(user)
            override fun removeKey(user: String) = throw EndToEndStore.Failure.Store(java.io.IOException("the key cannot be deleted"))
        }
        val store = EndToEndStore(dir, keys)
        assertTrue(store.save(byteArrayOf(1), "1221"))  // a file whose key is gone
        assertTrue(dir.setWritable(false, false))  // the delete fails (and so does the marker: this store's memory keeps it)
        expectFailure("stateFileLocked") { store.start("1221") }
        expectFailure("stateFileLocked") { store.start("1221") }
        assertTrue(dir.setWritable(true, false))
        assertNull("the old state is never loaded", store.start("1221").state)
        assertFalse(stateFile(dir, "1221").exists())
    }

    @Test fun forget_removes_the_key_the_state_and_the_marker() {
        val dir = tempDirectory()
        val store = store(dir)
        store.start("1221")
        assertTrue(store.save(byteArrayOf(1), "1221"))
        marker(dir, "1221").writeBytes(ByteArray(0))
        store.forget("1221")
        assertFalse(stateFile(dir, "1221").exists())
        assertFalse(marker(dir, "1221").exists())
        assertFalse(keyFile(dir, "1221").exists())
        assertTrue("the key is gone", keys(dir).key("1221").isNew)
    }

    @Test fun the_namespace_is_a_directory_inside_the_base_that_start_makes() {
        val base = tempDirectory()
        for (namespace in listOf("org.wisesip.messenger.expo", "../x", "a/b", "..", "")) {
            val store = EndToEndStore.of(namespace, base, wrapper())
            store.start("1221")
            assertTrue("namespace '$namespace'", store.save(byteArrayOf(3), "1221"))
        }
        val inside = base.list()!!.toList()
        assertTrue("a plain namespace is the directory's name", "org.wisesip.messenger.expo" in inside)
        assertEquals("one directory per namespace, all inside the base", 5, inside.size)
        assertTrue(base.parentFile!!.list()!!.contains(base.name))
    }

    // Android's own cases

    @Test fun the_failures_carry_the_codes_of_the_javascript_contract() {
        assertEquals("stateUnreadable", EndToEndStore.Failure.StateUnreadable().code)
        assertEquals("stateFileLocked", EndToEndStore.Failure.StaleLocked().code)
        assertEquals("endToEndStore", EndToEndStore.Failure.Store(java.io.IOException("x")).code)
    }

    @Test fun a_directory_that_cannot_be_made_refuses_the_start() {
        val base = tempDirectory()
        val notADirectory = File(base, "file").apply { writeBytes(byteArrayOf(1)) }
        expectFailure("endToEndStore") { store(File(notADirectory, "ns")).start("1221") }
    }

    @Test fun a_start_never_prints_its_key_or_state() {
        val dir = tempDirectory()
        val wrapper = wrapper()
        val store = store(dir, wrapper)
        store.start("1221")
        store.save(byteArrayOf(42, 43, 44), "1221")
        val text = store(dir, wrapper).start("1221").toString() + EndToEndStore.Key(ByteArray(32) { 7 }, true).toString()
        assertFalse(text.contains("42, 43") || text.contains("7, 7"))
    }

    // Starts: a failed save of an earlier start of the same user is late and does nothing (JavaScript cannot tell them apart)

    @Test fun a_failure_of_the_current_start_is_claimed_once() {
        val starts = EndToEndStore.Starts()
        val start = starts.begin("ns", "1221")
        assertTrue(starts.claim("ns", "1221", start))
        assertFalse("a second failure of the same start is spent", starts.claim("ns", "1221", start))
    }

    @Test fun a_late_failure_of_an_earlier_start_is_not_claimed() {
        val starts = EndToEndStore.Starts()
        val earlier = starts.begin("ns", "1221")
        val later = starts.begin("ns", "1221")
        assertFalse(starts.claim("ns", "1221", earlier))
        assertTrue(starts.claim("ns", "1221", later))
    }

    @Test fun forgetting_a_user_makes_its_earlier_starts_late() {
        val starts = EndToEndStore.Starts()
        val start = starts.begin("ns", "1221")
        starts.retire("ns", "1221")
        assertFalse(starts.claim("ns", "1221", start))
    }

    @Test fun starts_of_other_users_and_namespaces_are_apart() {
        val starts = EndToEndStore.Starts()
        val one = starts.begin("ns", "1221")
        starts.begin("ns", "1222")
        starts.begin("other", "1221")
        assertTrue(starts.claim("ns", "1221", one))
    }
}
