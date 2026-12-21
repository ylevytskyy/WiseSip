package org.wisesip.expo

import android.security.keystore.KeyGenParameterSpec
import android.security.keystore.KeyProperties
import java.io.File
import java.io.FileOutputStream
import java.io.IOException
import java.security.KeyStore
import java.security.SecureRandom
import javax.crypto.Cipher
import javax.crypto.KeyGenerator
import javax.crypto.SecretKey
import javax.crypto.spec.GCMParameterSpec

/**
 * The end-to-end key and state of the module's accounts, per app-chosen namespace (the Android twin of ios/EndToEndStore.swift): in
 * `filesDir/<namespace>/`, the user's 32-byte key wrapped by the Android Keystore AES-GCM key of alias `<namespace>` (`<hex user>.key`),
 * the state (`<hex user>.state`), and a `<hex user>.stale` marker while a state that lags the Core could not be deleted. Nothing here
 * logs a key or a state; [Start] and [Key] print lengths only.
 */
class EndToEndStore(val directory: File, private val keys: Keys) {
    /**
     * What a start of an account gets: its key, the state to load (null: a new identity) and whether the user must be told that a lost
     * key made it a new identity (a state file was there, its key was not).
     */
    class Start(val key: ByteArray, val state: ByteArray?, val newIdentity: Boolean) {
        override fun toString() = "Start(key=${key.size} bytes, state=${state?.let { "${it.size} bytes" } ?: "none"}, newIdentity=$newIdentity)"
    }

    /** The key of a user and whether this call made it (there was none). */
    class Key(val data: ByteArray, val isNew: Boolean) {
        override fun toString() = "Key(${data.size} bytes, isNew=$isNew)"
    }

    /**
     * Why the store refused; [code] is what JavaScript gets. `stateUnreadable`: a state file is there and cannot be read (it is kept).
     * `stateFileLocked`: a state that must go cannot be deleted yet (a save failed earlier, or its key was lost). `endToEndStore`: the Keystore, the key file
     * or the directory failed.
     */
    sealed class Failure(val code: String, message: String, cause: Throwable? = null) : Exception(message, cause) {
        class StateUnreadable : Failure("stateUnreadable", "the end-to-end state file cannot be read; it is kept")
        class StaleLocked : Failure("stateFileLocked", "an end-to-end state that must go (it lags the Core, or its key was lost) cannot be deleted yet; it is kept")
        class Store(cause: Throwable) : Failure("endToEndStore", "the end-to-end store failed (${cause.javaClass.simpleName})", cause)
    }

    /** Where the 32-byte keys live. */
    interface Keys {
        /** Made once per user and returned unchanged afterwards; `isNew` is true only for the call that made it. Throws [Failure.Store]. */
        fun key(user: String): Key

        /** No key is left for the user (also when there was none). Throws [Failure.Store]. */
        fun removeKey(user: String)
    }

    /** Seals a key for the disk: the Android Keystore on a device, a JVM key in tests. Either may throw. */
    interface KeyWrapper {
        fun wrap(plain: ByteArray): ByteArray

        fun unwrap(wrapped: ByteArray): ByteArray
    }

    /** AES-256-GCM under [secretKey]: the output is the 12-byte IV the cipher chose, then the ciphertext and its 16-byte tag. */
    class AesGcmWrapper(private val secretKey: () -> SecretKey) : KeyWrapper {
        override fun wrap(plain: ByteArray): ByteArray {
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.ENCRYPT_MODE, secretKey())  // the cipher picks a random IV (the Keystore insists on it)
            val iv = cipher.iv
            check(iv.size == IV_LENGTH) { "unexpected IV length" }
            return iv + cipher.doFinal(plain)
        }

        override fun unwrap(wrapped: ByteArray): ByteArray {
            if (wrapped.size < IV_LENGTH + TAG_BITS / 8) throw IOException("a wrapped key is too short")
            val cipher = Cipher.getInstance(TRANSFORMATION)
            cipher.init(Cipher.DECRYPT_MODE, secretKey(), GCMParameterSpec(TAG_BITS, wrapped, 0, IV_LENGTH))
            return cipher.doFinal(wrapped, IV_LENGTH, wrapped.size - IV_LENGTH)
        }

        companion object {
            const val TRANSFORMATION = "AES/GCM/NoPadding"
            const val IV_LENGTH = 12
            const val TAG_BITS = 128
        }
    }

    /**
     * The keys as files `<hex user>.key` in [directory], each wrapped by [wrapper]. A key file that cannot be read or unwrapped is a
     * [Failure.Store] and is kept: it is never taken for a missing key, which would replace the identity.
     */
    class WrappedKeys(val directory: File, private val wrapper: KeyWrapper) : Keys {
        private val lock = Any()

        private fun file(user: String) = File(directory, StateFile.name(user) + ".key")

        override fun key(user: String): Key = synchronized(lock) {
            val file = file(user)
            try {
                if (file.exists()) {
                    val data = wrapper.unwrap(file.readBytes())
                    if (data.size != KEY_LENGTH) throw IOException("a stored key has the wrong length")
                    return Key(data, isNew = false)
                }
                val key = randomKey()
                if (!writeAtomically(file, wrapper.wrap(key))) throw IOException("the key file cannot be written")
                Key(key, isNew = true)
            } catch (e: Failure) {
                throw e
            } catch (e: Exception) {
                throw Failure.Store(e)
            }
        }

        override fun removeKey(user: String) = synchronized(lock) {
            val file = file(user)
            if (!file.delete() && file.exists()) throw Failure.Store(IOException("the key file cannot be deleted"))
        }
    }

    /** The E2E state blob of each account, one file per user in [directory]. Any thread may call it (the SDK saves on a Core thread). */
    class StateFile(val directory: File) {
        private fun file(user: String) = File(directory, name(user) + ".state")

        /** Null when the user has no file; throws when a file is there and cannot be read, so it is never taken for a missing one. */
        fun load(user: String): ByteArray? {
            val file = file(user)
            if (!file.exists()) return null
            return file.readBytes()
        }

        /** Atomic (a temporary file in the same directory, synced, then renamed over the old one); false: nothing was written. */
        fun save(blob: ByteArray, user: String): Boolean = writeAtomically(file(user), blob)

        /** True when no file is left for the user (also when there was none); false when the delete failed. */
        fun remove(user: String): Boolean {
            val file = file(user)
            return file.delete() || !file.exists()
        }

        companion object {
            /** The user as lowercase hex of its UTF-8 bytes: no separator, dot or NUL can reach the file system. */
            fun name(user: String): String = user.toByteArray(Charsets.UTF_8).joinToString("") { "%02x".format(it) }
        }
    }

    /**
     * Which start of each namespace and user owns its state file now. A failed save names its start: only the current one is handled,
     * once ([claim]); a late failure of an earlier start (the account was removed and added again, or forgotten) does nothing, since
     * JavaScript cannot tell the old phone's event from the new one's.
     */
    class Starts {
        private val lock = Any()
        private val generations = HashMap<String, Long>()

        private fun slot(namespace: String, user: String) = "$namespace\u0000$user"

        /** A new start owns the file; its generation goes with its saves. */
        fun begin(namespace: String, user: String): Long = synchronized(lock) {
            val next = (generations[slot(namespace, user)] ?: 0L) + 1
            generations[slot(namespace, user)] = next
            next
        }

        /** True for the first failure of the current start; it spends the start, so later failures of it are ignored. */
        fun claim(namespace: String, user: String, generation: Long): Boolean = synchronized(lock) {
            val slot = slot(namespace, user)
            if (generations[slot] != generation) return false
            generations[slot] = generation + 1
            true
        }

        /** The user's key and state were forgotten: every earlier start is late. */
        fun retire(namespace: String, user: String): Unit = synchronized(lock) {
            generations[slot(namespace, user)] = (generations[slot(namespace, user)] ?: 0L) + 1
        }
    }

    private val file = StateFile(directory)
    private val lock = Any()

    /** Users whose failed save left a file that could not be deleted, for when the marker could not be written either. */
    private val stale = HashSet<String>()

    private fun marker(user: String) = File(directory, StateFile.name(user) + ".stale")

    /**
     * Before an account starts: a stale state is deleted first ([Failure.StaleLocked] while it cannot be); the file is read before the
     * key is made ([Failure.StateUnreadable], the file kept, no key made: a key stored now would count as the old file's key at the next
     * start); a key made now cannot open an old file, so the file is deleted and the start is a new identity
     * ([Failure.StaleLocked] while it cannot be deleted, the new key removed again).
     */
    fun start(user: String): Start = synchronized(lock) {
        if (!directory.isDirectory && !directory.mkdirs() && !directory.isDirectory) {
            throw Failure.Store(IOException("the end-to-end directory cannot be made"))
        }
        val marker = marker(user)
        if (user in stale || marker.exists()) {
            if (!file.remove(user)) throw Failure.StaleLocked()
            // A marker left behind would delete a good state at every later start.
            if (!marker.delete() && marker.exists()) throw Failure.StaleLocked()
            stale -= user
        }
        val saved = try {
            file.load(user)
        } catch (_: IOException) {
            throw Failure.StateUnreadable()
        }
        val key = keys.key(user)
        if (key.isNew && saved != null) {
            // The file left beside the new key would be loaded with it at every later start (and refused by the Core): while it
            // cannot be deleted, the key goes too, so the next start meets the same case again; if even that fails, it is stale.
            if (!file.remove(user)) {
                try {
                    keys.removeKey(user)
                } catch (_: Failure) {
                    stale += user
                    writeAtomically(marker, ByteArray(0))
                }
                throw Failure.StaleLocked()
            }
            return Start(key.data, null, newIdentity = true)
        }
        Start(key.data, if (key.isNew) null else saved, newIdentity = false)
    }

    /** The SDK's `save`: on a Core thread, before the Core goes on. False: nothing was written (see [saveFailed]). */
    fun save(blob: ByteArray, user: String): Boolean = file.save(blob, user)

    /**
     * After a failed save, once the account is stopped: the file lags the Core, so it is deleted; when that fails, a marker (and, if
     * even that fails, this store's memory) keeps the next start from loading it. True: the file is gone.
     */
    fun saveFailed(user: String): Boolean = synchronized(lock) {
        if (file.remove(user)) return true
        stale += user
        writeAtomically(marker(user), ByteArray(0))
        false
    }

    /** Deletes the user's key, state and marker (the account was removed). Throws [Failure.Store] when the key cannot be deleted. */
    fun forget(user: String): Unit = synchronized(lock) {
        keys.removeKey(user)
        file.remove(user)
        marker(user).delete()
        stale -= user
    }

    companion object {
        const val KEY_LENGTH = 32

        private val random = SecureRandom()

        fun randomKey(): ByteArray = ByteArray(KEY_LENGTH).also { random.nextBytes(it) }

        /**
         * A namespace of ASCII letters, digits, `.`, `-` and `_` is its own name; any other (a path, `..`, empty) is `~` and its hex,
         * which no plain name can be.
         */
        fun directoryName(namespace: String): String {
            val plain = namespace.isNotEmpty() && namespace != "." && namespace != ".." &&
                namespace.all { it in 'a'..'z' || it in 'A'..'Z' || it in '0'..'9' || it == '.' || it == '_' || it == '-' }
            return if (plain) namespace else "~" + StateFile.name(namespace)
        }

        /** The store of [namespace] in [base] (the app's `filesDir`), its keys wrapped by [wrapper]. */
        fun of(namespace: String, base: File, wrapper: KeyWrapper): EndToEndStore {
            val directory = File(base, directoryName(namespace))
            return EndToEndStore(directory, WrappedKeys(directory, wrapper))
        }

        /** [of] with the Android Keystore AES-GCM key of alias [namespace] as the wrapper. */
        fun onDevice(namespace: String, filesDir: File): EndToEndStore = of(namespace, filesDir, AesGcmWrapper { keystoreKey(namespace) })

        private const val KEYSTORE = "AndroidKeyStore"
        private val keystoreLock = Any()

        /** The Keystore's AES-256-GCM key of [alias], made on first use; it never leaves the Keystore. */
        private fun keystoreKey(alias: String): SecretKey = synchronized(keystoreLock) {
            val store = KeyStore.getInstance(KEYSTORE).apply { load(null) }
            (store.getKey(alias, null) as? SecretKey)?.let { return it }
            val generator = KeyGenerator.getInstance(KeyProperties.KEY_ALGORITHM_AES, KEYSTORE)
            generator.init(
                KeyGenParameterSpec.Builder(alias, KeyProperties.PURPOSE_ENCRYPT or KeyProperties.PURPOSE_DECRYPT)
                    .setBlockModes(KeyProperties.BLOCK_MODE_GCM)
                    .setEncryptionPaddings(KeyProperties.ENCRYPTION_PADDING_NONE)
                    .setKeySize(256)
                    .build(),
            )
            generator.generateKey()
        }

        /** Writes [bytes] to a temporary file beside [target], syncs it and renames it over [target]; false: [target] is unchanged. */
        private fun writeAtomically(target: File, bytes: ByteArray): Boolean {
            var temporary: File? = null
            return try {
                temporary = File.createTempFile(".${target.name}.", ".tmp", target.parentFile)
                FileOutputStream(temporary).use { out ->
                    out.write(bytes)
                    out.fd.sync()
                }
                temporary.renameTo(target).also { if (it) temporary = null }
            } catch (_: Exception) {
                false
            } finally {
                temporary?.delete()
            }
        }
    }
}
