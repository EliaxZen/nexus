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
    @JvmStatic external fun rate(first: Boolean): Int
}
