package io.github.stalingino.cuelock

/** The Rust engine, `crates/android`. */
object Native {
    init {
        System.loadLibrary("cuelock")
    }

    fun interface Listener {
        /** Called from engine threads with one update as JSON. */
        fun onUpdate(json: String)
    }

    external fun init(dir: String)
    external fun languages(): String

    /** Blocks on the network. */
    external fun find(query: String): String

    /** A handle for the calls below, or 0 if the request was malformed. */
    external fun start(request: String, listener: Listener): Long
    external fun push(handle: Long, samples: ShortArray, count: Int)
    external fun nudge(handle: Long, seconds: Double): Double
    /** "steady", "fast" or "off". */
    external fun captions(handle: Long, mode: String)
    external fun stop(handle: Long)
}
