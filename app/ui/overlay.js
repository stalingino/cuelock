const { listen } = window.__TAURI__.event;
const look = { size: 34, raise: 8 };
let now = { text: "", live: false };

// A fresh element each time: transparent windows can keep stale pixels when
// one is resized in place.
function draw() {
  document.body.replaceChildren();
  if (!now.text) return;
  const line = document.createElement("div");
  line.id = "line";
  line.className = now.live ? "live" : "";
  line.textContent = now.text;
  line.style.fontSize = `${now.live ? look.size * 0.8 : look.size}px`;
  line.style.marginBottom = `${look.raise}vh`;
  document.body.append(line);
}

listen("subtitle", ({ payload }) => { now = payload; draw(); });
listen("look", ({ payload }) => { Object.assign(look, payload); draw(); });
