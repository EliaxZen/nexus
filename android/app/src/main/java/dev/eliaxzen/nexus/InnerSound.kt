package dev.eliaxzen.nexus

import android.annotation.SuppressLint
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.projection.MediaProjection
import android.os.Process
import android.util.Log

/** O som dos outros apps, para ir junto com a tela. O próprio NEXUS fica de fora: ninguém ouve eco. */
@android.annotation.TargetApi(29)
class InnerSound(projection: MediaProjection) {
    @Volatile private var running = true

    @SuppressLint("MissingPermission") // sem a permissão do microfone, o Android recusa e a tela vai sem som
    private val rec = AudioRecord.Builder()
        .setAudioPlaybackCaptureConfig(
            AudioPlaybackCaptureConfiguration.Builder(projection)
                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                .excludeUid(Process.myUid())
                .build(),
        )
        .setAudioFormat(AudioFormat.Builder().setEncoding(AudioFormat.ENCODING_PCM_16BIT).setSampleRate(48_000).setChannelMask(AudioFormat.CHANNEL_IN_STEREO).build())
        .setBufferSizeInBytes(BLOCK * 2 * 4)
        .build()

    private val thread = Thread({
        Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
        val b = ShortArray(BLOCK)
        try {
            rec.startRecording()
            while (running) {
                val n = rec.read(b, 0, b.size)
                if (n < 0) break
                Native.innerSound(b, n)
            }
        } catch (e: Exception) {
            Log.w("nexus", "som interno", e)
        }
        rec.release()
    }, "nexus-som").apply { start() }

    fun stop() {
        running = false
        thread.join(500)
    }

    private companion object {
        const val BLOCK = 960 * 2 // 20 ms em estéreo
    }
}
