package dev.local.androidai

/**
 * JNI entry points implemented in `src/jni_api.rs` of the Rust crate.
 *
 * The native library is loaded once; `startEngine` returns immediately after
 * spawning the server thread, so nothing here blocks the UI thread.
 */
object RustBridge {
    init {
        System.loadLibrary("android_ai")
    }

    /**
     * Returns the port the local gateway listens on, or 0 on failure.
     *
     * @param bindAll true -> 0.0.0.0 (LAN / tunnel), false -> 127.0.0.1
     * @param ctx 0 = auto from device RAM
     * @param threads 0 = auto from CPU cores
     */
    external fun startEngine(
        modelPath: String?,
        port: Int,
        bindAll: Boolean,
        ctx: Int,
        threads: Int,
        apiKey: String?,
    ): Int

    /** Stops the server thread. Returns true when it was running. */
    external fun stopEngine(): Boolean

    /** JSON: {running, port, model, llama, usable_mb, n_ctx, n_threads, cores}. */
    external fun status(): String
}
