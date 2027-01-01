package io.github.stalingino.cuelock

import android.annotation.SuppressLint
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.ServiceInfo
import android.content.res.Configuration
import android.graphics.Color
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.MediaRecorder
import android.media.projection.MediaProjection
import android.media.projection.MediaProjectionManager
import android.os.Build
import android.os.Handler
import android.os.IBinder
import android.os.Looper
import android.os.PowerManager
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.style.ForegroundColorSpan
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject

/** Listens, runs the engine and shows the caption box while other apps are in front. */
class CaptionService : Service() {
    private val main = Handler(Looper.getMainLooper())
    private var handle = 0L
    private var box: CaptionBox? = null
    private var projection: MediaProjection? = null
    private var recorder: AudioRecord? = null
    private var pump: Thread? = null
    private var microphone = false
    private var captioned = false
    private val awake by lazy {
        getSystemService(PowerManager::class.java)
            .newWakeLock(PowerManager.PARTIAL_WAKE_LOCK, "cuelock:download")
            .apply { setReferenceCounted(false) }
    }
    @Volatile private var listening = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        val request = intent?.getStringExtra(REQUEST)
        if (intent?.action == STOP || request == null) {
            finish(null)
            return START_NOT_STICKY
        }
        close()
        microphone = JSONObject(request).getBoolean("microphone")
        val type = if (microphone) ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE
        else ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PROJECTION
        // The constant is from Android 11; earlier versions need no type for it.
        if (microphone && Build.VERSION.SDK_INT < Build.VERSION_CODES.R) startForeground(1, notification())
        else startForeground(1, notification(), type)
        try {
            begin(request, intent)
        } catch (e: Exception) {
            finish(e.message ?: "Android refused to share audio")
        }
        return START_NOT_STICKY
    }

    private fun begin(request: String, intent: Intent) {
        val audio = record(intent)
        Status.begin(request)
        captioned = false
        box = CaptionBox(this, nudge = { if (handle == 0L) 0.0 else Native.nudge(handle, it) }, close = { finish(null) })
        Status.onScreen = { box?.refresh() }
        Status.setCaptions = { if (handle != 0L) Native.captions(handle, it) }
        Status.setColours = { if (handle != 0L) Native.colours(handle, it) }
        lateinit var mine: Native.Listener
        mine = Native.Listener { json -> main.post { if (current === mine) onUpdate(JSONObject(json)) } }
        current = mine
        handle = Native.start(request, mine)
        check(handle != 0L) { "That request made no sense to the engine" }

        recorder = audio
        listening = true
        audio.startRecording()
        val target = handle
        val check = if (microphone) null
        else ShareCheck(getSystemService(AudioManager::class.java), RATE) { main.post { if (current === mine) onSilence(it) } }
        pump = Thread({
            val buffer = ShortArray(RATE / 20)
            while (listening) {
                val n = audio.read(buffer, 0, buffer.size)
                if (n < 0) break
                if (check?.consider(buffer, n) == true) buffer.fill(0)
                if (n > 0) Native.push(target, buffer, n)
            }
            check?.release()
        }, "audio").apply { start() }
    }

    private var current: Native.Listener? = null

    // MainActivity asks for RECORD_AUDIO before starting this service.
    @SuppressLint("MissingPermission")
    private fun record(intent: Intent): AudioRecord {
        val format = AudioFormat.Builder()
            .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
            .setSampleRate(RATE)
            .setChannelMask(AudioFormat.CHANNEL_IN_MONO)
            .build()
        val builder = AudioRecord.Builder().setAudioFormat(format).setBufferSizeInBytes(RATE)
        if (microphone) {
            builder.setAudioSource(MediaRecorder.AudioSource.VOICE_RECOGNITION)
        } else {
            @Suppress("DEPRECATION")
            val consent: Intent = intent.getParcelableExtra(CONSENT) ?: error("Android did not grant audio access")
            val p = getSystemService(MediaProjectionManager::class.java)
                .getMediaProjection(android.app.Activity.RESULT_OK, consent)
                ?: error("Android did not grant audio access")
            p.registerCallback(object : MediaProjection.Callback() {
                override fun onStop() {
                    if (projection === p) finish("Android ended audio sharing. This also happens when the screen locks.")
                }
            }, main)
            projection = p
            builder.setAudioPlaybackCaptureConfig(
                AudioPlaybackCaptureConfiguration.Builder(p)
                    .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                    .addMatchingUsage(AudioAttributes.USAGE_GAME)
                    .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                    .build(),
            )
        }
        return builder.build().also { check(it.state == AudioRecord.STATE_INITIALIZED) { "Could not start listening" } }
    }

    private fun coloured(spans: JSONArray): CharSequence {
        val text = SpannableStringBuilder()
        for (i in 0 until spans.length()) {
            val s = spans.getJSONObject(i)
            val from = text.length
            text.append(s.getString("text"))
            if (!s.isNull("colour")) {
                val colour = ForegroundColorSpan(Color.parseColor(s.getString("colour")))
                text.setSpan(colour, from, text.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            }
        }
        return text
    }

    private fun onSilence(why: ShareCheck.Result) {
        if (Status.silence == why) return
        Status.silence = why
        Log.i("Cuelock", "No sound: $why")
        if (Status.state?.getString("kind") == "noAudio") showSilence()
    }

    private fun showSilence() = box?.show(
        when {
            microphone -> "The microphone hears nothing"
            Status.silence == ShareCheck.Result.BLOCKED -> "This app keeps its sound from Cuelock. Open Cuelock to use the microphone instead."
            Status.silence == ShareCheck.Result.NOT_SHARING -> "Android is not sharing sound. Open Cuelock to fix it."
            else -> "No sound yet. Play something."
        },
        CaptionBox.Kind.STATUS,
    )

    private fun onUpdate(u: JSONObject) {
        val b = box ?: return
        when (u.getString("kind")) {
            "subtitle" -> {
                val live = u.getBoolean("live")
                if (u.getJSONArray("spans").length() > 0) captioned = true
                b.show(coloured(u.getJSONArray("spans")), if (live) CaptionBox.Kind.LIVE else CaptionBox.Kind.SUBTITLE)
                return
            }
            "downloading" -> {
                // Renewed as it goes on, so a stuck download cannot drain the battery.
                awake.acquire(60_000)
                b.show("Downloading the speech model: ${100 * u.getLong("done") / u.getLong("total")}%", CaptionBox.Kind.STATUS)
            }
            "preparing" -> b.show("Getting ready", CaptionBox.Kind.STATUS)
            // Repeated while captions run, and must not cover them.
            "listening" -> if (!captioned) b.show("Listening for dialogue", CaptionBox.Kind.STATUS)
            "noAudio" -> showSilence()
            "stopped" -> {
                finish(if (u.isNull("error")) null else u.getString("error"))
                return
            }
        }
        Status.update(u)
    }

    override fun onConfigurationChanged(c: Configuration) {
        super.onConfigurationChanged(c)
        box?.place()
    }

    private fun close() {
        current = null
        listening = false
        recorder?.run { runCatching { stop() } }
        // The pump must be done with the handle before the engine frees it.
        pump?.join()
        recorder?.release()
        if (handle != 0L) Native.stop(handle)
        val p = projection
        projection = null
        p?.stop()
        Status.onScreen = null
        Status.setCaptions = null
        Status.setColours = null
        box?.remove()
        handle = 0
        pump = null
        recorder = null
        box = null
    }

    private fun finish(error: String?) {
        close()
        Status.end(error)
        stopForeground(STOP_FOREGROUND_REMOVE)
        stopSelf()
    }

    override fun onDestroy() {
        close()
        if (Status.running) Status.end(null)
        super.onDestroy()
    }

    private fun notification(): Notification {
        val manager = getSystemService(NotificationManager::class.java)
        manager.createNotificationChannel(
            NotificationChannel("running", "While subtitles are on", NotificationManager.IMPORTANCE_LOW),
        )
        val open = PendingIntent.getActivity(this, 0, Intent(this, MainActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        val stop = PendingIntent.getService(
            this, 1, Intent(this, CaptionService::class.java).setAction(STOP), PendingIntent.FLAG_IMMUTABLE,
        )
        return Notification.Builder(this, "running")
            .setSmallIcon(R.drawable.ic_status)
            .setContentTitle("Subtitles are on")
            .setContentText(if (microphone) "Listening through the microphone" else "Listening to this phone\u2019s audio")
            .setContentIntent(open)
            .setOngoing(true)
            .addAction(Notification.Action.Builder(null, "Stop", stop).build())
            .build()
    }

    companion object {
        private const val RATE = 16_000
        private const val REQUEST = "request"
        private const val CONSENT = "consent"
        private const val STOP = "stop"

        fun start(context: Context, request: JSONObject, consent: Intent?) {
            context.startForegroundService(
                Intent(context, CaptionService::class.java)
                    .putExtra(REQUEST, request.toString())
                    .putExtra(CONSENT, consent),
            )
        }

        fun stop(context: Context) {
            context.stopService(Intent(context, CaptionService::class.java))
        }
    }
}
