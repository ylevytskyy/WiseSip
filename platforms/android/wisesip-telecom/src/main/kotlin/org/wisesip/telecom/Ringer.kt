package org.wisesip.telecom

import android.content.Context
import android.media.AudioAttributes
import android.media.AudioManager
import android.media.Ringtone
import android.media.RingtoneManager
import android.net.Uri
import android.os.Build
import android.os.VibrationEffect
import android.os.Vibrator
import android.os.VibratorManager

/** The phone's ringer switch. */
internal enum class RingerMode { Silent, Vibrate, Normal }

/** What plays while a call rings here. */
internal interface Ringer {
    fun start(sound: Boolean, vibrate: Boolean)
    fun stop()
}

internal fun ringerModeOf(context: Context): RingerMode =
    when (context.getSystemService(AudioManager::class.java).ringerMode) {
        AudioManager.RINGER_MODE_SILENT -> RingerMode.Silent
        AudioManager.RINGER_MODE_VIBRATE -> RingerMode.Vibrate
        else -> RingerMode.Normal
    }

/** The real [Ringer]: the ringtone on the ring stream, looping, and a repeating vibration. */
internal class SystemRinger(context: Context, private val ringtone: Uri?) : Ringer {
    private val app = context.applicationContext
    private var playing: Ringtone? = null

    @Synchronized
    override fun start(sound: Boolean, vibrate: Boolean) {
        stop()
        if (sound) {
            val tone = RingtoneManager.getRingtone(app, ringtone ?: RingtoneManager.getDefaultUri(RingtoneManager.TYPE_RINGTONE))
            if (tone != null) {
                tone.audioAttributes = AudioAttributes.Builder()
                    .setUsage(AudioAttributes.USAGE_NOTIFICATION_RINGTONE)
                    .setContentType(AudioAttributes.CONTENT_TYPE_SONIFICATION)
                    .build()
                if (Build.VERSION.SDK_INT >= 28) tone.isLooping = true
                tone.play()
                playing = tone
            }
        }
        if (vibrate) vibrator().vibrate(VibrationEffect.createWaveform(PATTERN, 0))
    }

    @Synchronized
    override fun stop() {
        playing?.stop()
        playing = null
        vibrator().cancel()
    }

    private fun vibrator(): Vibrator =
        if (Build.VERSION.SDK_INT >= 31) app.getSystemService(VibratorManager::class.java).defaultVibrator
        else @Suppress("DEPRECATION") app.getSystemService(Context.VIBRATOR_SERVICE) as Vibrator

    private companion object {
        val PATTERN = longArrayOf(0, 800, 800)
    }
}
