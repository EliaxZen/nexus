package dev.eliaxzen.nexus

/** Funções implementadas em app/src/platform.rs. */
object Native {
    init { System.loadLibrary("nexus_app") }

    @JvmStatic external fun link(text: String)
    @JvmStatic external fun micReady()
    @JvmStatic external fun shareStarted(width: Int, height: Int, fps: Int)
    @JvmStatic external fun shareStopped()
    @JvmStatic external fun encoded(data: ByteArray, key: Boolean, ptsUs: Long)
    @JvmStatic external fun needsKey(): Boolean
    @JvmStatic external fun viewers(): Int
    /** 1 microfone, 2 som, 3 sair, 4 e 5 ligação telefônica começou e terminou. */
    @JvmStatic external fun action(what: Int)
    /** Conta escolhida; vazio se desistiu. */
    @JvmStatic external fun account(name: String)
    /** Foto escolhida, em JPEG; vazia se não abriu. */
    @JvmStatic external fun photo(data: ByteArray)
    @JvmStatic external fun innerSound(stereo: ShortArray, count: Int)
    @JvmStatic external fun rate(first: Boolean): Int
}
