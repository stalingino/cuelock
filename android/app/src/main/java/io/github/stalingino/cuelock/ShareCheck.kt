package io.github.stalingino.cuelock

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioTrack
import android.os.SystemClock
import kotlin.math.PI
import kotlin.math.abs
import kotlin.math.sin

/**
 * Tells why nothing is heard. Android hands over plain silence for an app that
 * blocks capture, which looks the same as sharing that does not work at all. So
 * while something is audibly playing, play a tone too faint to notice and see
 * whether that one arrives.
 */
class ShareCheck(private val manager: AudioManager, private val rate: Int, private val tell: (Result) -> Unit) {
    enum class Result { NOTHING_PLAYING, BLOCKED, NOT_SHARING }

    private val began = SystemClock.elapsedRealtime()
    private var next = began + 6_000
    private var tone: AudioTrack? = null
    private var toneEnds = 0L
    private var arrived = false
    private var done = false

    /** Look at captured samples. True if they are ours and nobody else's business. */
    fun consider(samples: ShortArray, count: Int): Boolean {
        if (done) return false
        val now = SystemClock.elapsedRealtime()
        var peak = 0
        for (i in 0 until count) peak = maxOf(peak, abs(samples[i].toInt()))
        if (tone != null) {
            // Louder than the tone, so the real thing has started.
            if (peak > 4 * LEVEL) return finish()
            if (peak > LEVEL / 8) arrived = true
            if (now > toneEnds) {
                release()
                next = now + 20_000
                tell(if (arrived) Result.BLOCKED else Result.NOT_SHARING)
            }
            return true
        }
        // The tail of the tone can still be on its way.
        if (peak in 1..4 * LEVEL && toneEnds != 0L && now < toneEnds + 1_000) return true
        if (peak > 3) return finish()
        if (now > next) {
            if (manager.isMusicActive) play() else {
                next = now + 2_000
                tell(Result.NOTHING_PLAYING)
            }
        }
        return false
    }

    private fun finish(): Boolean {
        release()
        done = true
        return false
    }

    private fun play() {
        arrived = false
        toneEnds = SystemClock.elapsedRealtime() + 1_500
        val wave = ShortArray(rate) { (LEVEL * sin(2 * PI * 440 * it / rate)).toInt().toShort() }
        tone = AudioTrack.Builder()
            .setAudioAttributes(AudioAttributes.Builder().setUsage(AudioAttributes.USAGE_MEDIA).build())
            .setAudioFormat(
                AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT).setSampleRate(rate)
                    .setChannelMask(AudioFormat.CHANNEL_OUT_MONO).build(),
            )
            .setTransferMode(AudioTrack.MODE_STATIC)
            .setBufferSizeInBytes(wave.size * 2)
            .build()
            .apply {
                write(wave, 0, wave.size)
                play()
            }
    }

    fun release() {
        tone?.release()
        tone = null
    }

    private companion object {
        /** Of 32767: about 54 decibels below full volume. */
        const val LEVEL = 64
    }
}
