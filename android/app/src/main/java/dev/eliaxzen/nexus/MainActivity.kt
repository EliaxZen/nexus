package dev.eliaxzen.nexus

import android.accounts.Account
import android.accounts.AccountManager
import android.accounts.OperationCanceledException
import android.Manifest.permission.POST_NOTIFICATIONS
import android.Manifest.permission.RECORD_AUDIO
import android.app.ActivityManager
import android.app.ApplicationExitInfo
import android.app.NativeActivity
import android.app.PendingIntent
import android.content.ClipData
import android.content.ClipboardManager
import android.content.Intent
import android.content.pm.PackageInstaller
import android.content.pm.PackageManager.PERMISSION_GRANTED
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.ImageDecoder
import android.graphics.Point
import android.media.projection.MediaProjectionManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.view.WindowManager
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.TimeUnit
import kotlin.math.roundToInt

/** A tela é toda desenhada pelo Rust. Aqui fica só o que o Android exige em Java/Kotlin. */
class MainActivity : NativeActivity() {
    private var share = IntArray(5)
    private val sound by lazy { Sound(applicationContext) }

    override fun onCreate(state: Bundle?) {
        Native // carrega a biblioteca antes de a NativeActivity chamá-la
        super.onCreate(state)
        if (state == null) open(intent)
    }

    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        open(intent)
    }

    private fun open(i: Intent?) {
        i?.data?.takeIf { it.scheme == "nexus" }?.let { Native.link(it.toString()) }
    }

    override fun onDestroy() {
        // Fechou o app nos recentes: a chamada termina junto.
        if (isFinishing) {
            sound.stop()
            stopService(Intent(this, CallService::class.java))
        }
        super.onDestroy()
    }

    // ---- chamados pelo Rust, de qualquer thread ----

    fun copyText(s: String) = runOnUiThread { clipboard().setPrimaryClip(ClipData.newPlainText("Convite do NEXUS", s)) }

    fun pasteText(): String = runCatching { clipboard().primaryClip?.getItemAt(0)?.coerceToText(this)?.toString() }.getOrNull().orEmpty().trim()

    private fun clipboard() = getSystemService(ClipboardManager::class.java)

    fun sendText(s: String) = runOnUiThread {
        val send = Intent(Intent.ACTION_SEND).setType("text/plain").putExtra(Intent.EXTRA_TEXT, s)
        startActivity(Intent.createChooser(send, "Enviar convite"))
    }

    /** Devolve se já dá para abrir o som; se não, [Native.micReady] avisa depois da resposta da pessoa. */
    fun inCall(on: Boolean): Boolean {
        val ask = mutableListOf(RECORD_AUDIO)
        if (Build.VERSION.SDK_INT >= 33) ask += POST_NOTIFICATIONS
        val missing = ask.filter { checkSelfPermission(it) != PERMISSION_GRANTED }
        runOnUiThread {
            if (on) {
                window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                sound.start()
                if (missing.isEmpty()) CallService.call(this) else requestPermissions(missing.toTypedArray(), ASK_MIC)
            } else {
                window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
                sound.stop()
                volumeControlStream = sound.stream()
                stopService(Intent(this, CallService::class.java))
            }
        }
        return missing.isEmpty()
    }

    override fun onRequestPermissionsResult(code: Int, names: Array<out String>, results: IntArray) {
        super.onRequestPermissionsResult(code, names, results)
        if (code != ASK_MIC) return
        CallService.call(this)
        Native.micReady()
    }

    fun openUrl(url: String) = runOnUiThread { runCatching { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } }

    fun device() = "${Build.MANUFACTURER} ${Build.MODEL} · Android ${Build.VERSION.RELEASE} (${Build.VERSION.SDK_INT}) · ${Build.SUPPORTED_ABIS.first()} · ${Build.HARDWARE}"

    /** Por que o app fechou da última vez, se foi por queda. Cada queda só aparece uma vez. */
    fun lastExit(): String {
        if (Build.VERSION.SDK_INT < 30) return ""
        val seen = getPreferences(MODE_PRIVATE)
        val i = getSystemService(ActivityManager::class.java).getHistoricalProcessExitReasons(null, 0, 1).firstOrNull() ?: return ""
        if (i.timestamp <= seen.getLong("saida", 0)) return ""
        seen.edit().putLong("saida", i.timestamp).apply()
        val why = when (i.reason) {
            ApplicationExitInfo.REASON_CRASH -> "erro no Kotlin"
            ApplicationExitInfo.REASON_CRASH_NATIVE -> "falha nativa"
            ApplicationExitInfo.REASON_ANR -> "parou de responder"
            else -> return ""
        }
        return "$why (${i.status}) ${i.description.orEmpty()}"
    }

    /** Voltar durante a chamada: a tela some, a conversa fica. */
    fun toBackground() = runOnUiThread { moveTaskToBack(true) }

    fun routes(): IntArray = sound.list()

    fun useRoute(kind: Int): Boolean {
        val call = sound.use(kind)
        runOnUiThread { volumeControlStream = sound.stream() }
        return call
    }

    fun innerSound() = Build.VERSION.SDK_INT >= 29

    fun callState(room: String, muted: Boolean, deafened: Boolean) = runOnUiThread { CallService.state(room, muted, deafened) }

    @Suppress("DEPRECATION")
    fun display(): IntArray {
        val p = Point()
        windowManager.defaultDisplay.getRealSize(p)
        return intArrayOf(p.x, p.y, windowManager.defaultDisplay.refreshRate.roundToInt())
    }

    fun startShare(width: Int, height: Int, fps: Int, bitrate: Int, withSound: Int) = runOnUiThread {
        share = intArrayOf(width, height, fps, bitrate, withSound)
        startActivityForResult(getSystemService(MediaProjectionManager::class.java).createScreenCaptureIntent(), ASK_SCREEN)
    }

    fun stopShare() = runOnUiThread { CallService.stopShare() }

    override fun onActivityResult(code: Int, result: Int, data: Intent?) {
        super.onActivityResult(code, result, data)
        if (code == ASK_ACCOUNT) return Native.account(data?.getStringExtra(AccountManager.KEY_ACCOUNT_NAME).orEmpty())
        if (code == ASK_PHOTO) {
            data?.data?.takeIf { result == RESULT_OK }?.let { u -> Thread { Native.photo(runCatching { photo(u) }.getOrDefault(ByteArray(0))) }.start() }
            return
        }
        if (code != ASK_SCREEN) return
        if (result == RESULT_OK && data != null) CallService.share(this, result, data, share) else Native.shareStopped()
    }

    // Contas do próprio Android: a biblioteca de login do Google não é livre e não pode ir junto com um app GPL.

    fun hasGoogle(): Boolean = runCatching { packageManager.getPackageInfo("com.google.android.gms", 0) }.isSuccess

    fun chooseAccount() = runOnUiThread {
        val i = AccountManager.newChooseAccountIntent(null, null, arrayOf(GOOGLE), null, null, null, null)
        runCatching { startActivityForResult(i, ASK_ACCOUNT) }.onFailure { Native.account("") }
    }

    /** Espera o sistema: nunca chamar da thread da tela. "" = sem autorização, "?" = falhou, tentar depois. */
    fun googleToken(name: String, type: String, ask: Boolean): String {
        val am = AccountManager.get(this)
        val who = Account(name, GOOGLE)
        fun get(): String {
            val f = if (ask) am.getAuthToken(who, type, null, this, null, null) else am.getAuthToken(who, type, null, false, null, null)
            return f.getResult(if (ask) 300L else 30L, TimeUnit.SECONDS).getString(AccountManager.KEY_AUTHTOKEN).orEmpty()
        }
        return try {
            // O sistema devolve o último acesso, talvez já vencido: descarta e pede outro.
            val old = get()
            if (old.isEmpty()) return ""
            am.invalidateAuthToken(GOOGLE, old)
            get()
        } catch (_: OperationCanceledException) {
            if (ask) "" else "?"
        } catch (_: Exception) {
            "?"
        }
    }

    fun pickPhoto() = runOnUiThread {
        val i = Intent(Intent.ACTION_GET_CONTENT).setType("image/*").addCategory(Intent.CATEGORY_OPENABLE)
        runCatching { startActivityForResult(i, ASK_PHOTO) }
    }

    /** O Android abre o que a galeria tiver, inclusive HEIC, já em pé. Sai um JPEG menor e sem metadados. */
    private fun photo(u: Uri): ByteArray {
        val b = if (Build.VERSION.SDK_INT >= 28) {
            ImageDecoder.decodeBitmap(ImageDecoder.createSource(contentResolver, u)) { d, info, _ ->
                val small = minOf(info.size.width, info.size.height)
                d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
                d.setTargetSampleSize(maxOf(1, small / 1024))
            }
        } else {
            val size = BitmapFactory.Options().apply { inJustDecodeBounds = true }
            contentResolver.openInputStream(u).use { BitmapFactory.decodeStream(it, null, size) }
            val o = BitmapFactory.Options().apply { inSampleSize = maxOf(1, minOf(size.outWidth, size.outHeight) / 1024) }
            contentResolver.openInputStream(u).use { BitmapFactory.decodeStream(it, null, o) }!!
        }
        return ByteArrayOutputStream().also { b.compress(Bitmap.CompressFormat.JPEG, 95, it) }.toByteArray()
    }

    /** O sistema mostra a confirmação e instala por cima, mantendo salas e preferências. */
    fun installApk(path: String) {
        Thread {
            val pi = packageManager.packageInstaller
            val id = pi.createSession(PackageInstaller.SessionParams(PackageInstaller.SessionParams.MODE_FULL_INSTALL))
            pi.openSession(id).use { s ->
                val f = File(path)
                s.openWrite("nexus.apk", 0, f.length()).use { out ->
                    f.inputStream().use { it.copyTo(out) }
                    s.fsync(out)
                }
                val flags = PendingIntent.FLAG_UPDATE_CURRENT or if (Build.VERSION.SDK_INT >= 31) PendingIntent.FLAG_MUTABLE else 0
                s.commit(PendingIntent.getBroadcast(this, id, Intent(this, InstallReceiver::class.java), flags).intentSender)
            }
        }.start()
    }

    private companion object {
        const val ASK_MIC = 1
        const val ASK_SCREEN = 2
        const val ASK_PHOTO = 3
        const val ASK_ACCOUNT = 4
        const val GOOGLE = "com.google"
    }
}
