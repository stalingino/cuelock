package io.github.stalingino.cuelock

import android.Manifest
import android.app.Activity
import android.app.AlertDialog
import android.content.Intent
import android.content.pm.PackageManager
import android.media.projection.MediaProjectionConfig
import android.media.projection.MediaProjectionManager
import android.net.ConnectivityManager
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.provider.OpenableColumns
import android.provider.Settings
import android.view.Gravity
import android.view.View
import android.view.WindowInsets
import android.view.inputmethod.InputMethodManager
import android.widget.AdapterView
import android.widget.ArrayAdapter
import android.widget.Button
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.RadioGroup
import android.widget.Spinner
import android.widget.Switch
import android.widget.TextView
import android.text.Editable
import android.text.TextWatcher
import android.view.inputmethod.EditorInfo
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.util.concurrent.Executors
import kotlin.math.abs

class MainActivity : Activity() {
    private class Language(val code: String, val name: String, val ready: Boolean) {
        override fun toString() = name
    }

    private val main = Handler(Looper.getMainLooper())
    private val network = Executors.newSingleThreadExecutor()
    private val prefs by lazy { getSharedPreferences("main", MODE_PRIVATE) }
    private var languages = emptyList<Language>()
    private var titles = emptyList<JSONObject>()
    private var season: Int? = null
    private var episode: Int? = null
    private var picked: JSONObject? = null
    private var files = emptyList<File>()
    private var searched = ""
    private var captions: String
        get() = prefs.getString("captionMode", null) ?: "steady"
        set(mode) = prefs.edit().putString("captionMode", mode).apply()
    private var colours: Boolean
        get() = prefs.getBoolean("colours", true)
        set(on) = prefs.edit().putBoolean("colours", on).apply()
    private val search = Runnable { search() }
    private val tick = object : Runnable {
        override fun run() {
            draw()
            main.postDelayed(this, 500)
        }
    }

    private fun <T : View> at(id: Int): T = findViewById(id)

    override fun onCreate(saved: Bundle?) {
        super.onCreate(saved)
        Native.init(filesDir.path)
        setContentView(R.layout.main)
        at<View>(R.id.root).setOnApplyWindowInsetsListener { v, insets ->
            if (Build.VERSION.SDK_INT >= 30) {
                val i = insets.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.ime() or WindowInsets.Type.displayCutout())
                v.setPadding(i.left, i.top, i.right, i.bottom)
                WindowInsets.CONSUMED
            } else {
                v.onApplyWindowInsets(insets)
            }
        }

        at<EditText>(R.id.query).apply {
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
                override fun afterTextChanged(s: Editable?) {
                    main.removeCallbacks(search)
                    main.postDelayed(search, 350)
                }
            })
            setOnEditorActionListener { v, action, _ ->
                if (action == EditorInfo.IME_ACTION_SEARCH) {
                    getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(v.windowToken, 0)
                }
                false
            }
        }
        at<Button>(R.id.files).setOnClickListener {
            val i = Intent(Intent.ACTION_OPEN_DOCUMENT).setType("*/*").addCategory(Intent.CATEGORY_OPENABLE)
                .putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
            startActivityForResult(i, FILES)
        }
        at<RadioGroup>(R.id.source).apply {
            check(if (prefs.getBoolean("microphone", false)) R.id.microphone else R.id.phone)
            setOnCheckedChangeListener { _, id -> prefs.edit().putBoolean("microphone", id == R.id.microphone).apply() }
        }
        for (id in CAPTION_PICKERS) {
            val picker = at<Spinner>(id)
            picker.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, CAPTIONS.values.toList())
            picker.setSelection(CAPTIONS.keys.indexOf(captions).coerceAtLeast(0))
            picker.onItemSelectedListener = object : AdapterView.OnItemSelectedListener {
                override fun onNothingSelected(p: AdapterView<*>?) = Unit
                override fun onItemSelected(p: AdapterView<*>?, v: View?, i: Int, l: Long) {
                    val mode = CAPTIONS.keys.elementAt(i)
                    if (mode == captions) return
                    captions = mode
                    for (other in CAPTION_PICKERS) at<Spinner>(other).setSelection(i)
                    Status.setCaptions?.invoke(mode)
                }
            }
        }
        for (id in COLOUR_SWITCHES) {
            at<Switch>(id).apply {
                isChecked = colours
                setOnCheckedChangeListener { _, on ->
                    if (on == colours) return@setOnCheckedChangeListener
                    colours = on
                    for (other in COLOUR_SWITCHES) at<Switch>(other).isChecked = on
                    Status.setColours?.invoke(on)
                }
            }
        }
        loadLanguages()
        at<Button>(R.id.start).setOnClickListener { begin() }
        at<Button>(R.id.stop).setOnClickListener { CaptionService.stop(this) }
        at<Button>(R.id.use_microphone).setOnClickListener {
            at<RadioGroup>(R.id.source).check(R.id.microphone)
            CaptionService.start(this, JSONObject(Status.request).put("microphone", true), null)
        }
        drawResults()
        hint(WITHOUT_EPISODE)
    }

    private fun loadLanguages() {
        val all = JSONArray(Native.languages())
        languages = (0 until all.length()).map { all.getJSONObject(it) }
            .map { Language(it.getString("code"), it.getString("name"), it.getBoolean("ready")) }
        for ((id, key) in listOf(R.id.spoken to "spoken", R.id.show to "show")) {
            val spinner = at<Spinner>(id)
            spinner.adapter = ArrayAdapter(this, android.R.layout.simple_spinner_dropdown_item, languages)
            spinner.setSelection(languages.indexOfFirst { it.code == prefs.getString(key, "en") }.coerceAtLeast(0))
            spinner.onItemSelectedListener = object : AdapterView.OnItemSelectedListener {
                override fun onNothingSelected(p: AdapterView<*>?) = Unit
                override fun onItemSelected(p: AdapterView<*>?, v: View?, i: Int, l: Long) {
                    val was = prefs.getString(key, "en")
                    if (languages[i].code == was) return
                    // Most people read the language they hear, until they say otherwise.
                    if (key == "spoken" && prefs.getString("show", "en") == was) at<Spinner>(R.id.show).setSelection(i)
                    prefs.edit().putString(key, languages[i].code).apply()
                }
            }
        }
    }

    override fun onStart() {
        super.onStart()
        Status.watcher = ::draw
        Status.screenOpen = true
        main.post(tick)
    }

    override fun onStop() {
        Status.watcher = null
        Status.screenOpen = false
        main.removeCallbacks(tick)
        super.onStop()
    }

    override fun onDestroy() {
        network.shutdown()
        super.onDestroy()
    }

    // ---- choosing ----

    private fun hint(s: String) {
        at<TextView>(R.id.hint).text = s
    }

    private fun search() {
        val query = at<EditText>(R.id.query).text.toString().trim()
        if (query == searched) return
        searched = query
        if (query.length < 2) {
            titles = emptyList()
            picked = null
            hint(WITHOUT_EPISODE)
            return drawResults()
        }
        hint("Searching\u2026")
        network.execute {
            val r = JSONObject(Native.find(query))
            main.post { if (query == searched && !isDestroyed) found(query, r) }
        }
    }

    private fun found(query: String, r: JSONObject) {
        if (r.has("error")) {
            searched = ""
            return hint("Search failed: ${r.getString("error")}")
        }
        val all = r.getJSONArray("titles")
        titles = (0 until all.length()).map { all.getJSONObject(it) }
        season = if (r.isNull("season")) null else r.getInt("season")
        episode = if (r.isNull("episode")) null else r.getInt("episode")
        picked = titles.firstOrNull()
        if (picked != null) files = emptyList()
        hint(
            when {
                picked == null -> "Nothing found for \u201c$query\u201d. Check the spelling, or use your own file."
                picked!!.getBoolean("series") && season == null -> "No episode given, so Cuelock will work out which one is playing."
                else -> "Pick the right one, then start."
            },
        )
        drawResults()
    }

    private fun drawResults() {
        val list = at<LinearLayout>(R.id.results)
        list.removeAllViews()
        val dp = resources.displayMetrics.density
        for (t in titles) {
            val series = t.getBoolean("series")
            val where = if (series && season != null) " S$season" + (episode?.let { "E$it" } ?: "") else ""
            list.addView(
                TextView(this).apply {
                    text = "${t.getString("name")}$where  \u00b7  ${if (series) "Series" else "Film"} ${t.getString("year")}"
                    textSize = 16f
                    minHeight = (48 * dp).toInt()
                    gravity = Gravity.CENTER_VERTICAL
                    setPadding((12 * dp).toInt(), 0, (12 * dp).toInt(), 0)
                    setBackgroundResource(R.drawable.title)
                    isActivated = t === picked
                    isSelected = isActivated
                    setTextColor(getColor(if (isActivated) R.color.on_mark else R.color.ink))
                    setOnClickListener {
                        picked = t
                        files = emptyList()
                        drawResults()
                    }
                },
                LinearLayout.LayoutParams(LinearLayout.LayoutParams.MATCH_PARENT, LinearLayout.LayoutParams.WRAP_CONTENT),
            )
        }
        at<Button>(R.id.files).text = when (files.size) {
            0 -> "Use my own subtitle files"
            1 -> "Using ${files[0].name}"
            else -> "Using ${files.size} subtitle files"
        }
        at<Button>(R.id.start).isEnabled = picked != null || files.isNotEmpty()
    }

    // ---- starting: one permission at a time, resuming here after each ----

    private val microphone get() = at<RadioGroup>(R.id.source).checkedRadioButtonId == R.id.microphone

    private fun begin(meteredOk: Boolean = false) {
        Status.error = null
        draw()
        if (!Settings.canDrawOverlays(this)) {
            AlertDialog.Builder(this)
                .setTitle("Allow subtitles over other apps")
                .setMessage("Turn on \u201cDisplay over other apps\u201d for Cuelock on the next screen, then come back.")
                .setPositiveButton("Open settings") { _, _ ->
                    startActivityForResult(
                        Intent(Settings.ACTION_MANAGE_OVERLAY_PERMISSION, Uri.parse("package:$packageName")), OVERLAY,
                    )
                }
                .setNegativeButton("Cancel", null)
                .show()
            return
        }
        val need = buildList {
            // Android files capturing other apps' audio under this one too.
            add(Manifest.permission.RECORD_AUDIO)
            if (Build.VERSION.SDK_INT >= 33 && !prefs.getBoolean("asked", false)) add(Manifest.permission.POST_NOTIFICATIONS)
        }.filter { checkSelfPermission(it) != PackageManager.PERMISSION_GRANTED }
        if (need.isNotEmpty()) {
            prefs.edit().putBoolean("asked", true).apply()
            return requestPermissions(need.toTypedArray(), PERMISSIONS)
        }
        val spoken = at<Spinner>(R.id.spoken).selectedItem as Language
        if (!spoken.ready && !meteredOk && getSystemService(ConnectivityManager::class.java).isActiveNetworkMetered) {
            AlertDialog.Builder(this)
                .setTitle("Download on mobile data?")
                .setMessage("Cuelock needs its speech model once, up to 670 MB. You are not on Wi-Fi.")
                .setPositiveButton("Download") { _, _ -> begin(meteredOk = true) }
                .setNegativeButton("Wait for Wi-Fi", null)
                .show()
            return
        }
        if (microphone) return launch(null)
        val m = getSystemService(MediaProjectionManager::class.java)
        startActivityForResult(
            if (Build.VERSION.SDK_INT >= 34) m.createScreenCaptureIntent(MediaProjectionConfig.createConfigForDefaultDisplay())
            else m.createScreenCaptureIntent(),
            CAPTURE,
        )
    }

    private fun launch(consent: Intent?) {
        val series = picked?.getBoolean("series") == true
        val request = JSONObject()
            .put("title", picked ?: JSONObject.NULL)
            .put("season", season.takeIf { series } ?: JSONObject.NULL)
            .put("episode", episode.takeIf { series } ?: JSONObject.NULL)
            .put("files", JSONArray(files.map { it.path }))
            .put("spoken", (at<Spinner>(R.id.spoken).selectedItem as Language).code)
            .put("show", (at<Spinner>(R.id.show).selectedItem as Language).code)
            .put("captions", captions)
            .put("colours", colours)
            .put("microphone", microphone)
        CaptionService.start(this, request, consent)
    }

    override fun onRequestPermissionsResult(code: Int, names: Array<String>, results: IntArray) {
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) return begin()
        Status.error = "Cuelock needs the audio permission to hear what is playing. You can allow it in the app\u2019s settings."
        draw()
    }

    @Deprecated("The replacement needs AndroidX")
    override fun onActivityResult(code: Int, result: Int, data: Intent?) {
        when (code) {
            OVERLAY -> if (Settings.canDrawOverlays(this)) begin()
            CAPTURE -> if (result == RESULT_OK && data != null) launch(data)
            FILES -> if (result == RESULT_OK && data != null) {
                val uris = data.clipData?.let { c -> (0 until c.itemCount).map { c.getItemAt(it).uri } } ?: listOfNotNull(data.data)
                files = uris.mapNotNull(::copy)
                if (files.isNotEmpty()) picked = null
                drawResults()
            }
        }
    }

    /** The engine reads plain files, so bring the chosen document into our own folder. */
    private fun copy(uri: Uri): File? = runCatching {
        val name = contentResolver.query(uri, arrayOf(OpenableColumns.DISPLAY_NAME), null, null, null)?.use {
            if (it.moveToFirst()) it.getString(0) else null
        } ?: "subtitles.srt"
        val out = File(File(cacheDir, "picked").apply { mkdirs() }, name.replace('/', '_'))
        contentResolver.openInputStream(uri)!!.use { from -> out.outputStream().use { from.copyTo(it) } }
        out
    }.getOrNull()

    // ---- running ----

    private fun draw() {
        at<View>(R.id.setup).visibility = if (Status.running) View.GONE else View.VISIBLE
        at<View>(R.id.running).visibility = if (Status.running) View.VISIBLE else View.GONE
        at<TextView>(R.id.error).apply {
            text = Status.error
            visibility = if (Status.error == null) View.GONE else View.VISIBLE
        }
        if (!Status.running) return
        val u = Status.state
        val kind = u?.getString("kind")
        val overMicrophone = Status.request.isNotEmpty() && JSONObject(Status.request).getBoolean("microphone")
        val stuck = kind == "noAudio" && !overMicrophone && Status.silence.let { it != null && it != ShareCheck.Result.NOTHING_PLAYING }
        at<View>(R.id.use_microphone).visibility = if (stuck) View.VISIBLE else View.GONE
        val (title, detail) = when (kind) {
            "downloading" -> "Getting ready" to
                "Downloading the speech model, one time only: ${u.getLong("done") / 1_000_000} of ${u.getLong("total") / 1_000_000} MB"
            "preparing" -> "Getting ready" to u.getString("detail")
            "listening" -> if (u.getInt("episodes") == 0) "Live captions" to "There is no subtitle file to match, so this is speech recognition."
            else "Listening" to "Waiting for enough dialogue to find your place. This usually takes about ten seconds of speech."
            "paused" -> "Paused" to "Subtitles continue when the sound does."
            "noAudio" -> when {
                overMicrophone -> "No sound yet" to "The microphone hears nothing. Play through a speaker, not headphones."
                Status.silence == ShareCheck.Result.BLOCKED -> "This app blocks Cuelock" to
                    "Something is playing, but the app keeps its sound from other apps. Kiwi and other browsers based on Chrome before version 150 always do. Use Firefox or current Chrome, or use the microphone and play through the speaker, not headphones."
                Status.silence == ShareCheck.Result.NOT_SHARING -> "Android is not sharing sound" to
                    "Something is playing, but this phone passes on nothing, not even Cuelock\u2019s own test tone. Stop and start again, or use the microphone and play through the speaker."
                else -> "No sound yet" to "Play something in another app."
            }
            "synced" -> "In sync" to u.getString("label") + ", " + time(Status.position()) +
                u.getDouble("speed").let { if (abs(it - 1) > 0.1) " at ${it}x" else "" }
            else -> "Starting" to ""
        }
        at<TextView>(R.id.state).apply {
            if (text.toString() != title) text = title
            val on = kind == "synced"
            setTextColor(getColor(if (on) R.color.on_mark else R.color.ink))
            if (on) setBackgroundResource(R.drawable.synced) else background = null
            val p = if (on) (10 * resources.displayMetrics.density).toInt() else 0
            setPadding(p, 0, p, 0)
        }
        at<TextView>(R.id.detail).text = detail
        at<ProgressBar>(R.id.progress).apply {
            visibility = if (kind == "downloading") View.VISIBLE else View.GONE
            if (kind == "downloading") progress = (1000 * u.getLong("done") / u.getLong("total")).toInt()
        }
        at<TextView>(R.id.notice).apply {
            text = Status.notice
            visibility = if (Status.notice == null) View.GONE else View.VISIBLE
        }
    }

    private fun time(s: Double): String {
        val t = s.toLong().coerceAtLeast(0)
        return if (t >= 3600) String.format("%d:%02d:%02d", t / 3600, t / 60 % 60, t % 60)
        else String.format("%02d:%02d", t / 60, t % 60)
    }

    private companion object {
        val CAPTIONS = linkedMapOf(
            "steady" to "Steady: words never change, about 2 s late",
            "fast" to "Fast: sooner, but gets corrected",
            "off" to "Off",
        )
        val COLOUR_SWITCHES = listOf(R.id.colours, R.id.colours_now)
        val CAPTION_PICKERS = listOf(R.id.captions, R.id.captions_now)
        const val OVERLAY = 1
        const val CAPTURE = 2
        const val FILES = 3
        const val PERMISSIONS = 4
        const val WITHOUT_EPISODE = "Leave out the episode and Cuelock works out which one is playing."
    }
}
