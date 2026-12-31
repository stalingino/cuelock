package io.github.stalingino.cuelock

import android.os.SystemClock
import org.json.JSONObject

/** What the running session last reported, shared by service and screen. Main thread only. */
object Status {
    var running = false
        private set
    var state: JSONObject? = null
        private set
    var notice: String? = null
        private set
    var error: String? = null
    private var since = 0L
    var watcher: (() -> Unit)? = null

    /** Whether our own screen is in front, where the box would only be in the way. */
    var screenOpen = false
        set(value) {
            field = value
            onScreen?.invoke()
        }
    var onScreen: (() -> Unit)? = null

    /** Changes the running session's caption mode. */
    var setCaptions: ((String) -> Unit)? = null

    /** Turns the running session's speaker colours on or off. */
    var setColours: ((Boolean) -> Unit)? = null

    fun begin() {
        running = true
        state = null
        notice = null
        error = null
        watcher?.invoke()
    }

    fun update(u: JSONObject) {
        if (u.getString("kind") == "notice") {
            notice = u.getString("text").ifEmpty { null }
        } else {
            state = u
            since = SystemClock.elapsedRealtime()
        }
        watcher?.invoke()
    }

    fun end(message: String?) {
        running = false
        error = message
        watcher?.invoke()
    }

    /** Playback position now, for a synced session. */
    fun position(): Double {
        val s = state ?: return 0.0
        return s.getDouble("position") + (SystemClock.elapsedRealtime() - since) / 1000.0 * s.getDouble("speed")
    }
}
