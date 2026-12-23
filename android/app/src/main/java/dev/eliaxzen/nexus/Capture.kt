package dev.eliaxzen.nexus

import android.content.Context
import android.graphics.Point
import android.hardware.display.DisplayManager
import android.hardware.display.VirtualDisplay
import android.media.MediaCodec
import android.media.MediaCodecInfo
import android.media.MediaFormat
import android.media.projection.MediaProjection
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.util.Log
import android.view.Display
import android.view.Surface
import kotlin.math.max
import kotlin.math.min

/**
 * Tela do celular -> codificador H.264 do aparelho -> Rust.
 * A imagem vai da tela ao codificador pela GPU, sem passar pelo processador.
 */
class Capture(private val c: Context, private val projection: MediaProjection, share: IntArray, private val onEnd: () -> Unit) {
    private val main = Handler(Looper.getMainLooper())
    private val longSide = max(share[0], share[1])
    private val fps = share[2]
    private val bitrate = share[3]
    private val withSound = share[4] != 0
    private var sound: InnerSound? = null
    private var screen: VirtualDisplay? = null
    @Volatile private var enc: Encoder? = null
    private var ended = false

    private val callback = object : MediaProjection.Callback() {
        override fun onStop() = stop() // parou pela notificação ou pela barra do sistema
    }

    fun start() {
        projection.registerCallback(callback, main)
        val e = Encoder(size()).also { enc = it }
        screen = projection.createVirtualDisplay("nexus", e.w, e.h, c.resources.configuration.densityDpi, DisplayManager.VIRTUAL_DISPLAY_FLAG_AUTO_MIRROR, e.surface, null, main)
        e.run()
        // Sem som interno a tela vai do mesmo jeito.
        if (withSound && Build.VERSION.SDK_INT >= 29) sound = runCatching { InnerSound(projection) }.onFailure { Log.w("nexus", "som interno", it) }.getOrNull()
    }

    /** Girou: o vídeo recomeça no formato novo, sem pedir autorização de novo. */
    fun rotated() {
        val old = enc ?: return
        val s = size()
        if ((s.x > s.y) == (old.w > old.h)) return
        old.finish()
        runCatching {
            val e = Encoder(s).also { enc = it }
            screen?.resize(e.w, e.h, c.resources.configuration.densityDpi)
            screen?.surface = e.surface
            e.run()
        }.onFailure {
            Log.e("nexus", "girar", it)
            stop()
        }
    }

    fun stop() {
        if (ended) return
        ended = true
        sound?.stop()
        enc?.finish()
        screen?.release()
        projection.unregisterCallback(callback)
        projection.stop()
        onEnd()
    }

    @Suppress("DEPRECATION")
    private fun size(): Point {
        val p = Point()
        c.getSystemService(DisplayManager::class.java).getDisplay(Display.DEFAULT_DISPLAY).getRealSize(p)
        val k = min(1.0, longSide.toDouble() / max(p.x, p.y))
        return Point((p.x * k).toInt(), (p.y * k).toInt())
    }

    private inner class Encoder(want: Point) {
        val codec: MediaCodec = MediaCodec.createEncoderByType(MIME)
        val surface: Surface
        val w: Int
        val h: Int
        private val rate: Int
        @Volatile private var running = true
        private lateinit var thread: Thread

        init {
            // Nem todo aparelho codifica no tamanho da própria tela: diminui até caber.
            val v = codec.codecInfo.getCapabilitiesForType(MIME).videoCapabilities
            var k = 1.0
            var x: Int
            var y: Int
            do {
                x = (want.x * k).toInt() / v.widthAlignment * v.widthAlignment
                y = (want.y * k).toInt() / v.heightAlignment * v.heightAlignment
                k -= 0.05
            } while (!v.isSizeSupported(x, y) && k > 0.2)
            w = x
            h = y
            rate = min(fps.toDouble(), runCatching { v.getSupportedFrameRatesFor(w, h).upper }.getOrDefault(30.0)).toInt().coerceAtLeast(1)
            val f = MediaFormat.createVideoFormat(MIME, w, h).apply {
                setInteger(MediaFormat.KEY_COLOR_FORMAT, MediaCodecInfo.CodecCapabilities.COLOR_FormatSurface)
                setInteger(MediaFormat.KEY_BIT_RATE, v.bitrateRange.clamp(bitrate))
                setInteger(MediaFormat.KEY_FRAME_RATE, rate)
                setInteger(MediaFormat.KEY_I_FRAME_INTERVAL, 60)
                setInteger(MediaFormat.KEY_PRIORITY, 0)
                setInteger(MediaFormat.KEY_MAX_B_FRAMES, 0)
                setLong(MediaFormat.KEY_REPEAT_PREVIOUS_FRAME_AFTER, 100_000)
                setInteger(MediaFormat.KEY_COLOR_STANDARD, MediaFormat.COLOR_STANDARD_BT709)
                setInteger(MediaFormat.KEY_COLOR_RANGE, MediaFormat.COLOR_RANGE_LIMITED)
                setInteger(MediaFormat.KEY_COLOR_TRANSFER, MediaFormat.COLOR_TRANSFER_SDR_VIDEO)
            }
            codec.configure(f, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
            surface = codec.createInputSurface()
        }

        fun run() {
            codec.start()
            Native.shareStarted(w, h, rate)
            thread = Thread({
                try {
                    loop()
                } catch (e: Exception) {
                    if (running) {
                        Log.e("nexus", "codificador", e)
                        main.post { stop() }
                    }
                }
            }, "nexus-tela").apply { start() }
        }

        fun finish() {
            running = false
            if (::thread.isInitialized) thread.join(1000)
            runCatching { codec.stop() }
            codec.release()
            surface.release()
        }

        private fun set(key: String, value: Int) = codec.setParameters(Bundle().apply { putInt(key, value) })

        private fun loop() {
            val info = MediaCodec.BufferInfo()
            var head = ByteArray(0)
            var suspended = false
            var lastOut = System.nanoTime()
            var lastAsk = 0L
            var lastRate = 0L
            while (running) {
                // Ninguém assistindo: não gasta bateria codificando.
                val idle = Native.viewers() == 0
                if (idle != suspended) {
                    suspended = idle
                    set(MediaCodec.PARAMETER_KEY_SUSPEND, if (idle) 1 else 0)
                }
                val now = System.nanoTime()
                if (!idle && now - lastRate > 1_000_000_000) {
                    val bits = Native.rate(lastRate == 0L)
                    if (bits > 0) set(MediaCodec.PARAMETER_KEY_VIDEO_BITRATE, bits)
                    lastRate = now
                }
                if (!idle && Native.needsKey() && now - lastAsk > 300_000_000) {
                    lastAsk = now
                    set(MediaCodec.PARAMETER_KEY_REQUEST_SYNC_FRAME, 0)
                    // Tela parada não gera quadros: reconectar a superfície força um novo.
                    if (now - lastOut > 250_000_000) main.post {
                        if (running) screen?.run { surface = null; surface = this@Encoder.surface }
                    }
                }
                val i = codec.dequeueOutputBuffer(info, 50_000)
                if (i < 0) continue
                val data = ByteArray(info.size)
                codec.getOutputBuffer(i)?.apply { position(info.offset) }?.get(data)
                codec.releaseOutputBuffer(i, false)
                if (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG != 0) {
                    head = data
                    continue
                }
                lastOut = System.nanoTime()
                val key = info.flags and MediaCodec.BUFFER_FLAG_KEY_FRAME != 0
                // Quem entra agora precisa do cabeçalho junto do quadro completo.
                Native.encoded(if (key) head + data else data, key, info.presentationTimeUs)
            }
        }
    }

    private companion object {
        const val MIME = MediaFormat.MIMETYPE_VIDEO_AVC
    }
}
