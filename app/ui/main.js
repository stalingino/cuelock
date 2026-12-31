const { invoke } = window.__TAURI__.core;
const { emitTo, listen } = window.__TAURI__.event;
const $ = (id) => document.getElementById(id);

// Preferences survive restarts; losing them is harmless.
const prefs = { spoken: "en", show: "en", captions: "steady", colours: true, size: 34, raise: 8 };
try { Object.assign(prefs, JSON.parse(localStorage.getItem("prefs"))); } catch {}
// Older versions stored on or off.
if (typeof prefs.captions !== "string") prefs.captions = prefs.captions ? "steady" : "off";
const save = () => { try { localStorage.setItem("prefs", JSON.stringify(prefs)); } catch {} };

let found = { titles: [], season: null, episode: null };
let picked = null;
let files = [];

function fail(message) {
  $("error").textContent = message ?? "";
  $("error").hidden = !message;
}

const where = () =>
  found.season ? ` S${found.season}` + (found.episode ? `E${found.episode}` : "") : "";

function draw() {
  $("results").replaceChildren(...found.titles.map((t) => {
    const b = document.createElement("button");
    b.type = "button";
    b.setAttribute("aria-pressed", String(picked?.id === t.id));
    const kind = document.createElement("small");
    kind.textContent = `${t.series ? "Series" : "Film"} ${t.year}`;
    b.append(t.name + (t.series ? where() : ""), kind);
    b.onclick = () => { picked = t; files = []; draw(); };
    b.ondblclick = start;
    const li = document.createElement("li");
    li.append(b);
    return li;
  }));
  $("files").textContent = files.length
    ? `Using ${files.length === 1 ? files[0].split(/[\\/]/).pop() : files.length + " subtitle files"}`
    : "Use my own subtitle files";
  $("start").disabled = !picked && !files.length;
}

let timer, latest = 0;
$("query").oninput = () => {
  clearTimeout(timer);
  timer = setTimeout(search, 300);
};
async function search() {
  const query = $("query").value.trim();
  const mine = ++latest;
  const hint = $("hint");
  if (query.length < 2) {
    found = { titles: [], season: null, episode: null };
    picked = null;
    hint.textContent = "Leave out the episode and Cuelock works out which one is playing.";
    return draw();
  }
  hint.textContent = "Searching…";
  try {
    const r = await invoke("find", { query });
    if (mine !== latest) return;
    found = r;
    picked = r.titles[0] ?? null;
    if (picked) files = [];
    hint.textContent = !picked ? `Nothing found for “${query}”. Check the spelling, or use your own file.`
      : picked.series && !r.season ? "No episode given, so Cuelock will work out which one is playing."
      : "Pick the right one, then start.";
    fail();
  } catch (e) {
    if (mine !== latest) return;
    hint.textContent = "";
    fail(`Search failed: ${e}. You can still use your own subtitle files.`);
  }
  draw();
}
$("query").onkeydown = async (e) => {
  if (e.key !== "Enter") return;
  clearTimeout(timer);
  await search();
  if (picked) start();
};

$("files").onclick = async () => {
  const chosen = await invoke("pick_files");
  if (chosen.length) { files = chosen; picked = null; draw(); }
};

async function start() {
  if ($("start").disabled) return;
  fail();
  const series = picked?.series;
  try {
    await invoke("start", { args: {
      title: picked, files,
      season: series ? found.season : null,
      episode: series ? found.episode : null,
      spoken: prefs.spoken, show: prefs.show, captions: prefs.captions, colours: prefs.colours,
    } });
    state("Starting", "");
    $("notice").hidden = true;
    $("offset").textContent = "0.0 s";
    look();
    swap(true);
  } catch (e) { fail(String(e)); }
}
$("start").onclick = start;
$("stop").onclick = () => invoke("stop");

function swap(running) {
  $("setup").hidden = running;
  $("running").hidden = !running;
}

let clock = null;
function state(title, detail, { synced = false, progress = null } = {}) {
  clearInterval(clock);
  $("state").textContent = title;
  $("detail").textContent = detail;
  document.querySelector(".now").classList.toggle("synced", synced);
  $("progress").hidden = progress === null;
  if (progress !== null) $("progress").value = progress;
}

const time = (s) => {
  const p = (n) => String(Math.floor(n)).padStart(2, "0");
  return (s >= 3600 ? `${Math.floor(s / 3600)}:` : "") + `${p(s / 60 % 60)}:${p(s % 60)}`;
};

listen("update", ({ payload: u }) => {
  switch (u.kind) {
    case "downloading":
      return state("Getting ready", `Downloading the speech model, one time only: ${Math.round(u.done / 1e6)} of ${Math.round(u.total / 1e6)} MB`, { progress: u.done / u.total });
    case "preparing": return state("Getting ready", u.detail);
    case "listening":
      if (!u.episodes) return state("Live captions", "There is no subtitle file to match, so this is speech recognition.");
      return state("Listening", "Waiting for enough dialogue to find your place. This usually takes about ten seconds of speech.");
    case "paused": return state("Paused", "Subtitles continue when the sound does.");
    case "noAudio": return state("No sound yet", "Play something. If it is already playing, allow Cuelock to record system audio in your privacy settings, then start again.");
    case "synced": {
      const from = performance.now();
      const tick = () => {
        $("detail").textContent = `${u.label}, ${time(Math.max(0, u.position + (performance.now() - from) / 1000 * u.speed))}` +
          (Math.abs(u.speed - 1) > 0.1 ? ` at ${u.speed}x` : "");
      };
      state("In sync", "", { synced: true });
      tick();
      clock = setInterval(tick, 500);
      return;
    }
    case "notice":
      $("notice").textContent = u.text;
      $("notice").hidden = !u.text;
      return;
    case "stopped":
      clearInterval(clock);
      swap(false);
      return fail(u.error ? `Stopped: ${u.error}` : null);
  }
});
listen("nudged", ({ payload }) => { $("offset").textContent = `${payload > 0 ? "+" : ""}${payload.toFixed(1)} s`; });
$("earlier").onclick = () => invoke("nudge", { seconds: 0.2 });
$("later").onclick = () => invoke("nudge", { seconds: -0.2 });

const look = () => emitTo("overlay", "look", { size: prefs.size, raise: prefs.raise });
for (const id of ["size", "raise"]) {
  $(id).value = prefs[id];
  $(id).oninput = () => { prefs[id] = Number($(id).value); save(); look(); };
}
const captions = document.querySelectorAll("select.captions");
for (const c of captions) {
  c.value = prefs.captions;
  c.onchange = () => {
    prefs.captions = c.value;
    for (const other of captions) other.value = c.value;
    save();
    invoke("captions", { mode: c.value });
  };
}

const colours = document.querySelectorAll("input.colours");
for (const c of colours) {
  c.checked = prefs.colours;
  c.onchange = () => {
    prefs.colours = c.checked;
    for (const other of colours) other.checked = c.checked;
    save();
    invoke("colours", { on: c.checked });
  };
}

invoke("languages").then((all) => {
  for (const id of ["spoken", "show"]) {
    $(id).append(...all.map((l) => new Option(l.name, l.code)));
    $(id).value = prefs[id];
    $(id).onchange = () => {
      // Most people read the language they hear, until they say otherwise.
      if (id === "spoken" && prefs.show === prefs.spoken) $("show").value = prefs.show = $(id).value;
      prefs[id] = $(id).value;
      save();
    };
  }
});
