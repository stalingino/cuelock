const { listen } = window.__TAURI__.event;
const line = document.getElementById("line");
let size = 34;
const fit = () => { line.style.fontSize = `${line.classList.contains("live") ? size * 0.8 : size}px`; };

listen("subtitle", ({ payload }) => {
  line.classList.toggle("live", payload.live);
  line.textContent = payload.text ?? "";
  fit();
});
listen("look", ({ payload }) => {
  size = payload.size;
  line.style.marginBottom = `${payload.raise}vh`;
  fit();
});
