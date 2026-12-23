package dev.eliaxzen.nexus

import android.content.Context
import android.media.AudioDeviceInfo
import android.media.AudioManager
import android.os.Build
import android.os.Handler
import android.os.Looper
import android.os.PowerManager

/** Por onde a conversa toca e por qual microfone ela sai. Os números são os mesmos de `platform::routes`. */
class Sound(private val c: Context) {
    private val am = c.getSystemService(AudioManager::class.java)
    private val main = Handler(Looper.getMainLooper())
    private var used = AUTO
    private var ear: PowerManager.WakeLock? = null

    /** Rotas que existem agora. Automático = o som de mídia do aparelho, com a melhor qualidade. */
    fun list(): IntArray {
        val types = if (Build.VERSION.SDK_INT >= 31) am.availableCommunicationDevices.map { it.type }
        else am.getDevices(AudioManager.GET_DEVICES_OUTPUTS).map { it.type }
        return intArrayOf(AUTO) + types.map(::kind).filter { it != AUTO }.distinct().sorted()
    }

    /** Devolve se o som deve abrir como ligação. */
    @Suppress("DEPRECATION")
    @Synchronized
    fun use(want: Int): Boolean {
        val kind = if (want in list()) want else AUTO
        if (kind == AUTO && used == AUTO) return false
        ear?.release()
        ear = null
        if (kind == AUTO) {
            if (Build.VERSION.SDK_INT >= 31) am.clearCommunicationDevice() else {
                am.stopBluetoothSco()
                am.isBluetoothScoOn = false
                am.isSpeakerphoneOn = false
            }
            am.mode = AudioManager.MODE_NORMAL
        } else {
            am.mode = AudioManager.MODE_IN_COMMUNICATION
            if (Build.VERSION.SDK_INT >= 31) {
                am.availableCommunicationDevices.firstOrNull { kind(it.type) == kind }?.let { am.setCommunicationDevice(it) }
            } else {
                am.isSpeakerphoneOn = kind == SPEAKER
                if (kind == BLUETOOTH) am.startBluetoothSco() else am.stopBluetoothSco()
                am.isBluetoothScoOn = kind == BLUETOOTH
            }
            if (kind == EAR) {
                // Celular no ouvido: a tela apaga e não encosta em nada.
                ear = c.getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PROXIMITY_SCREEN_OFF_WAKE_LOCK, "nexus:ouvido").apply { acquire(12 * 3600_000L) }
            }
        }
        used = kind
        return kind != AUTO
    }

    /** O botão de volume do aparelho mexe no som que está em uso. */
    fun stream() = if (used == AUTO) AudioManager.STREAM_MUSIC else AudioManager.STREAM_VOICE_CALL

    private var inPhone = false
    private val watch = object : Runnable {
        override fun run() {
            val now = am.mode == AudioManager.MODE_IN_CALL || am.mode == AudioManager.MODE_RINGTONE
            if (now != inPhone) {
                inPhone = now
                Native.action(if (now) PHONE_ON else PHONE_OFF)
            }
            main.postDelayed(this, 1000)
        }
    }

    /** Ligação telefônica durante a conversa: a sala fica em silêncio até ela acabar. */
    fun start() {
        main.removeCallbacks(watch)
        main.post(watch)
    }

    fun stop() {
        main.removeCallbacks(watch)
        inPhone = false
        use(AUTO)
    }

    companion object {
        const val AUTO = 0
        const val SPEAKER = 1
        const val EAR = 2
        const val WIRE = 3
        const val BLUETOOTH = 4
        private const val PHONE_ON = 4
        private const val PHONE_OFF = 5

        private fun kind(type: Int) = when (type) {
            AudioDeviceInfo.TYPE_BUILTIN_SPEAKER -> SPEAKER
            AudioDeviceInfo.TYPE_BUILTIN_EARPIECE -> EAR
            AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET -> WIRE
            AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_BLE_HEADSET -> BLUETOOTH
            else -> AUTO
        }
    }
}
