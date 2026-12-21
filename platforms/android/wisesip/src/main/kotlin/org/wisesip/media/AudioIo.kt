package org.wisesip.media

import android.annotation.SuppressLint
import android.content.Context
import android.media.AudioAttributes
import android.media.AudioDeviceInfo
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.util.Log

/** Where the sound of a call goes. */
internal enum class AudioOutput { Default, Earpiece, Speaker, Bluetooth, WiredHeadset }

/** The `AudioDeviceInfo` types that count as [output]; none for [AudioOutput.Default]. */
internal fun deviceTypesOf(output: AudioOutput): List<Int> = when (output) {
    AudioOutput.Default -> emptyList()
    AudioOutput.Earpiece -> listOf(AudioDeviceInfo.TYPE_BUILTIN_EARPIECE)
    AudioOutput.Speaker -> listOf(AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
    AudioOutput.Bluetooth -> listOf(AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_BLE_HEADSET)
    AudioOutput.WiredHeadset ->
        listOf(AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET)
}

/**
 * The microphone and the speaker of a call: an `AudioRecord` with the voice-communication source
 * at 48000 Hz mono pushing pieces of 20 ms to [onMicrophone], and an `AudioTrack` with the
 * voice-communication usage playing what the Core gives to [play]. While any of them runs, the audio mode
 * is `MODE_IN_COMMUNICATION` ([SharedAudioMode]). What starts and stops in which order is [AudioSession]'s.
 */
internal class AudioIo(context: Context, private val onMicrophone: (ShortArray) -> Unit) : AudioDriver {
    private val manager = context.getSystemService(Context.AUDIO_SERVICE) as AudioManager
    private val session = AudioSession(
        processAudioMode,
        object : ModeAccess {
            override var mode: Int
                get() = manager.mode
                set(value) {
                    manager.mode = value
                }
        },
        ::buildSpeaker,
        ::buildMicrophone,
    )

    /** The runs of the microphone: a reader can outlive its own. */
    private val runs = DeviceRuns()

    /** The speaker while it runs. */
    @Volatile
    private var track: AudioTrack? = null

    @Volatile
    private var route = AudioOutput.Default

    override fun start(microphone: Boolean): Boolean = session.start(microphone)

    override fun stop() = session.stop()

    override fun setRoute(route: AudioOutput) {
        this.route = route
        applyRoute()
    }

    /** The speaker plays to the first device of the route's kind; no such device, or the default route, leaves the system's choice. */
    private fun applyRoute() {
        val output = track ?: return
        val types = deviceTypesOf(route)
        val devices = manager.getDevices(AudioManager.GET_DEVICES_OUTPUTS)
        output.preferredDevice = types.firstNotNullOfOrNull { type -> devices.firstOrNull { it.type == type } }
    }

    override fun play(samples: ShortArray, sampleRate: Int) {
        val output = track
        if (output == null || sampleRate != RATE) return
        // Never wait: a full buffer drops the piece rather than stall the Core's audio thread.
        output.write(samples, 0, samples.size, AudioTrack.WRITE_NON_BLOCKING)
    }

    private fun buildSpeaker(): AudioPart? {
        val output = try {
            buildTrack()
        } catch (e: IllegalArgumentException) {
            Log.w(TAG, "no speaker: $e")
            return null
        } catch (e: UnsupportedOperationException) {
            Log.w(TAG, "no speaker: $e")
            return null
        }
        return object : AudioPart {
            override fun start() {
                output.play()
                track = output
                applyRoute()
            }

            override fun stop() {
                track = null
                output.stop()
            }

            override fun release() = output.release()
        }
    }

    private fun buildMicrophone(): AudioPart? {
        val input = buildRecord() ?: return null
        val recorder = object : Recorder {
            override fun start() = input.startRecording()
            override fun read(piece: ShortArray) = input.read(piece, 0, piece.size, AudioRecord.READ_BLOCKING)
            override fun stop() = input.stop()
            override fun release() = input.release()
        }
        return microphonePart(recorder, PIECE, runs, onMicrophone)
    }

    private fun buildTrack(): AudioTrack {
        val minimum = AudioTrack.getMinBufferSize(RATE, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT)
        return AudioTrack.Builder()
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_VOICE_COMMUNICATION)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SPEECH)
                    .build(),
            )
            .setAudioFormat(
                AudioFormat.Builder()
                    .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                    .setSampleRate(RATE)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                    .build(),
            )
            .setTransferMode(AudioTrack.MODE_STREAM)
            .setBufferSizeInBytes(maxOf(minimum, RATE * BYTES_PER_SAMPLE / BUFFER_DIVISOR))
            .build()
    }

    @SuppressLint("MissingPermission") // The controller asks for the microphone only with the permission.
    private fun buildRecord(): AudioRecord? {
        val minimum = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        if (minimum <= 0) return null
        return try {
            AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION, RATE, AudioFormat.CHANNEL_IN_MONO,
                AudioFormat.ENCODING_PCM_16BIT, maxOf(minimum, PIECE * BYTES_PER_SAMPLE * PIECES_BUFFERED),
            ).takeIf { it.state == AudioRecord.STATE_INITIALIZED }
        } catch (e: SecurityException) {
            Log.w(TAG, "no microphone: $e")
            null
        }
    }

    private companion object {
        /** One for the process, as the mode is. */
        val processAudioMode = SharedAudioMode(AudioManager.MODE_IN_COMMUNICATION)

        const val TAG = "WiseSipAudio"
        const val RATE = 48_000

        /** 20 ms at [RATE]. */
        const val PIECE = 960
        const val BYTES_PER_SAMPLE = 2
        const val PIECES_BUFFERED = 8

        /** The speaker's buffer holds 1/[BUFFER_DIVISOR] second. */
        const val BUFFER_DIVISOR = 5
    }
}
