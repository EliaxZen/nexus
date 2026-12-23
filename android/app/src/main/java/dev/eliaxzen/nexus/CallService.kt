package dev.eliaxzen.nexus

import android.Manifest.permission.RECORD_AUDIO
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Person
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.graphics.drawable.Icon
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.PowerManager

/** Mantém a chamada e a transmissão vivas com o app em segundo plano. */
class CallService : Service() {
    private var capture: Capture? = null
    private var wake: PowerManager.WakeLock? = null

    override fun onBind(i: Intent?) = null

    override fun onCreate() {
        me = this
        getSystemService(NotificationManager::class.java)
            .createNotificationChannel(NotificationChannel(CHANNEL, "Chamada em andamento", NotificationManager.IMPORTANCE_LOW))
        wake = getSystemService(PowerManager::class.java).newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "nexus:chamada").apply { acquire(12 * 3600_000L) }
    }

    @Suppress("DEPRECATION")
    override fun onStartCommand(i: Intent?, flags: Int, id: Int): Int {
        val what = i?.getIntExtra("action", 0) ?: 0
        if (what != 0) {
            Native.action(what)
            return START_NOT_STICKY
        }
        val token = i?.getParcelableExtra<Intent>("token")
        foreground(token != null || capture != null)
        if (token != null) runCatching {
            capture?.stop()
            // O Android exige o serviço já em primeiro plano antes de entregar a tela.
            val p = getSystemService(MediaProjectionManager::class.java).getMediaProjection(i.getIntExtra("result", 0), token)!!
            capture = Capture(this, p, i.getIntArrayExtra("share")!!) { ended() }.also { it.start() }
        }.onFailure {
            android.util.Log.e("nexus", "transmissão", it)
            ended()
        }
        return START_NOT_STICKY
    }

    private fun ended() {
        capture = null
        Native.shareStopped()
        if (me != null) foreground(false)
    }

    private fun foreground(sharing: Boolean) {
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val leave = act(3)
        val b = Notification.Builder(this, CHANNEL)
            .setSmallIcon(R.drawable.ic_call)
            .setContentTitle(if (sharing) "Compartilhando sua tela" else room.ifEmpty { "Você está em uma sala" })
            .setContentText(if (deafened) "Som desligado" else if (muted) "Microfone desligado" else "Toque para voltar ao NEXUS")
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(button(R.drawable.ic_mic, if (muted) "Ativar mic" else "Desligar mic", act(1)))
        if (Build.VERSION.SDK_INT >= 31) {
            // O sistema já põe o botão de sair e destaca a chamada na barra.
            b.setStyle(Notification.CallStyle.forOngoingCall(Person.Builder().setName(room.ifEmpty { "NEXUS" }).setImportant(true).build(), leave))
        } else {
            b.addAction(button(R.drawable.ic_ear, if (deafened) "Ativar som" else "Desligar som", act(2)))
            b.addAction(button(R.drawable.ic_leave, "Sair", leave))
        }
        val n = b.build()
        if (Build.VERSION.SDK_INT < 30) return startForeground(1, n)
        val mic = checkSelfPermission(RECORD_AUDIO) == PERMISSION_GRANTED
        var type = if (mic) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE else ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
        if (sharing) type = type or ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION
        startForeground(1, n, type)
    }

    private fun act(what: Int) =
        PendingIntent.getService(this, what, Intent(this, CallService::class.java).putExtra("action", what), PendingIntent.FLAG_IMMUTABLE or PendingIntent.FLAG_UPDATE_CURRENT)

    private fun button(icon: Int, text: String, intent: PendingIntent) = Notification.Action.Builder(Icon.createWithResource(this, icon), text, intent).build()

    override fun onConfigurationChanged(c: Configuration) {
        super.onConfigurationChanged(c)
        capture?.rotated()
    }

    override fun onDestroy() {
        me = null
        capture?.stop()
        wake?.release()
    }

    companion object {
        private const val CHANNEL = "chamada"
        private var me: CallService? = null
        private var room = ""
        private var muted = false
        private var deafened = false

        /** Mantém os botões da notificação de acordo com a sala. */
        fun state(room: String, muted: Boolean, deafened: Boolean) {
            this.room = room
            this.muted = muted
            this.deafened = deafened
            me?.run { runCatching { foreground(capture != null) } }
        }

        fun call(c: Context) {
            // Se o app acabou de ir para segundo plano o Android recusa; a chamada segue enquanto ele deixar.
            runCatching { c.startForegroundService(Intent(c, CallService::class.java)) }
        }

        fun share(c: Context, result: Int, token: Intent, share: IntArray) {
            c.startForegroundService(Intent(c, CallService::class.java).putExtra("result", result).putExtra("token", token).putExtra("share", share))
        }

        fun stopShare() {
            me?.capture?.stop()
        }
    }
}
