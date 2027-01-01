package io.github.stalingino.cuelock

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Paint
import android.graphics.PixelFormat
import android.graphics.Typeface
import android.util.TypedValue
import android.view.Gravity
import android.view.LayoutInflater
import android.view.MotionEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.WindowManager
import android.widget.TextView
import kotlin.math.abs
import kotlin.math.min

/** The subtitle box drawn over other apps. Drag to move, tap for controls. */
@SuppressLint("InflateParams", "ClickableViewAccessibility")
class CaptionBox(context: Context, nudge: (Double) -> Double, close: () -> Unit) {
    private val windows = context.getSystemService(WindowManager::class.java)
    private val metrics = context.resources.displayMetrics
    private val prefs = context.getSharedPreferences("caption", Context.MODE_PRIVATE)
    private val view = LayoutInflater.from(context).inflate(R.layout.caption, null)
    private val line: TextView = view.findViewById(R.id.line)
    private val controls: View = view.findViewById(R.id.controls)
    private var size = prefs.getFloat("size", 20f)
    private var height = prefs.getFloat("height", 0.74f)
    private var text: CharSequence = ""
    private var dragging = false
    private var kind = Kind.STATUS

    private val params = WindowManager.LayoutParams(
        0, WindowManager.LayoutParams.WRAP_CONTENT,
        WindowManager.LayoutParams.TYPE_APPLICATION_OVERLAY,
        // The microphone setup has nothing else keeping the screen awake.
        WindowManager.LayoutParams.FLAG_NOT_FOCUSABLE or WindowManager.LayoutParams.FLAG_LAYOUT_NO_LIMITS or
            WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON,
        PixelFormat.TRANSLUCENT,
    ).apply {
        gravity = Gravity.TOP or Gravity.CENTER_HORIZONTAL
        title = "Cuelock subtitles"
    }

    init {
        place()
        view.visibility = View.GONE
        windows.addView(view, params)
        view.setOnTouchListener(Drag())
        // Growing by a line or by the controls must not push it off the screen.
        view.addOnLayoutChangeListener { _, _, top, _, bottom, _, _, _, _ -> view.post { keepOnScreen(bottom - top) } }
        val offset: TextView = view.findViewById(R.id.offset)
        fun shift(by: Double) {
            offset.text = String.format("%+.1f s", nudge(by))
        }
        offset.text = "0.0 s"
        view.findViewById<View>(R.id.earlier).setOnClickListener { shift(0.2) }
        view.findViewById<View>(R.id.later).setOnClickListener { shift(-0.2) }
        view.findViewById<View>(R.id.smaller).setOnClickListener { resize(-2f) }
        view.findViewById<View>(R.id.larger).setOnClickListener { resize(2f) }
        view.findViewById<View>(R.id.close).setOnClickListener { close() }
    }

    enum class Kind { SUBTITLE, LIVE, STATUS }

    fun show(message: CharSequence, kind: Kind) {
        text = message
        line.text = message
        this.kind = kind
        line.gravity = if (kind == Kind.LIVE) Gravity.START else Gravity.CENTER
        line.setTypeface(null, if (kind == Kind.SUBTITLE) Typeface.BOLD else Typeface.NORMAL)
        fit()
        line.setTextColor(if (kind == Kind.LIVE) 0xFFF7DC8A.toInt() else 0xFFFFFFFF.toInt())
        refresh()
    }

    private fun fit() {
        var px = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_SP, size, metrics)
        if (kind != Kind.SUBTITLE) px *= 0.8f
        if (kind == Kind.LIVE) {
            // Live captions come as full lines; on a narrow screen, shrink them a
            // little rather than let each one spill a word onto another line.
            val room = params.width - 2 * 20 * metrics.density
            val line = Paint().apply { textSize = px }.measureText(FULL_LINE)
            px *= (room / line).coerceIn(0.75f, 1f)
        }
        line.setTextSize(TypedValue.COMPLEX_UNIT_PX, px)
    }

    fun refresh() {
        line.visibility = if (text.isEmpty()) View.GONE else View.VISIBLE
        val empty = text.isEmpty() && controls.visibility != View.VISIBLE
        view.visibility = if (empty || Status.screenOpen) View.GONE else View.VISIBLE
    }

    private fun resize(by: Float) {
        size = (size + by).coerceIn(12f, 40f)
        fit()
        prefs.edit().putFloat("size", size).apply()
    }

    /** Also called when the screen turns. */
    fun place() {
        val margin = 12 * metrics.density
        params.width = min(metrics.widthPixels - 2 * margin, 640 * metrics.density).toInt()
        params.x = 0
        params.y = (metrics.heightPixels * height).toInt()
        if (view.isAttachedToWindow) windows.updateViewLayout(view, params)
    }

    private fun keepOnScreen(tall: Int) {
        val wanted = (metrics.heightPixels * height).toInt()
        val y = wanted.coerceAtMost((metrics.heightPixels - tall).coerceAtLeast(0))
        if (!dragging && y != params.y && view.isAttachedToWindow) {
            params.y = y
            windows.updateViewLayout(view, params)
        }
    }

    fun remove() = windows.removeViewImmediate(view)

    private companion object {
        /** As long as the engine makes them. */
        const val FULL_LINE = "the subject of a bear's singing. Since the"
    }

    private inner class Drag : View.OnTouchListener {
        private val slop = ViewConfiguration.get(view.context).scaledTouchSlop
        private var downX = 0f
        private var downY = 0f
        private var fromX = 0
        private var fromY = 0
        private var moved = false

        override fun onTouch(v: View, e: MotionEvent): Boolean {
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    downX = e.rawX
                    downY = e.rawY
                    fromX = params.x
                    fromY = params.y
                    moved = false
                }
                MotionEvent.ACTION_MOVE -> {
                    val dx = e.rawX - downX
                    val dy = e.rawY - downY
                    if (moved || abs(dx) > slop || abs(dy) > slop) {
                        moved = true
                        dragging = true
                        val room = (metrics.widthPixels - params.width) / 2
                        params.x = (fromX + dx.toInt()).coerceIn(-room, room)
                        params.y = (fromY + dy.toInt()).coerceIn(0, (metrics.heightPixels - v.height).coerceAtLeast(0))
                        windows.updateViewLayout(view, params)
                    }
                }
                MotionEvent.ACTION_CANCEL -> dragging = false
                MotionEvent.ACTION_UP -> if (moved) {
                    dragging = false
                    height = params.y / metrics.heightPixels.toFloat()
                    prefs.edit().putFloat("height", height).apply()
                } else {
                    controls.visibility = if (controls.visibility == View.VISIBLE) View.GONE else View.VISIBLE
                    refresh()
                }
            }
            return true
        }
    }
}
