// Renders the frames the backend sends to the overlay and OBS windows.
// Plain script on purpose: these pages must paint instantly and never fail.
(() => {
  "use strict";
  const { invoke } = window.__TAURI__.core;
  const { listen } = window.__TAURI__.event;
  const kind = document.body.dataset.kind;
  const img = document.getElementById("map");
  const frame = document.getElementById("frame");
  const FLEX = { start: "flex-start", center: "center", end: "flex-end" };

  function render(f) {
    if (!f || !f.src) {
      img.hidden = true;
      img.removeAttribute("src");
      return;
    }
    if (img.getAttribute("src") !== f.src) img.src = f.src;
    img.hidden = false;
    img.style.width = `${f.width}px`;
    img.style.opacity = f.opacity == null ? "" : String(f.opacity);
    img.style.transform = `rotate(${f.rotation || 0}deg)`;
    if (frame && f.layout) {
      frame.style.width = `${f.layout.width}px`;
      frame.style.height = `${f.layout.height}px`;
      document.body.style.justifyContent = FLEX[f.layout.align.x] || "center";
      document.body.style.alignItems = FLEX[f.layout.align.y] || "center";
    }
    document.body.classList.toggle("positioning", kind === "overlay" && f.positioning === true);
  }

  document.addEventListener("mousedown", (e) => {
    if (e.button === 0 && document.body.classList.contains("positioning")) {
      window.__TAURI__.window.getCurrentWindow().startDragging();
    }
  });

  const report = (event) => invoke("overlay_report", { kind, event }).catch(() => {});
  img.addEventListener("error", () => { img.hidden = true; report("image-error"); });
  img.addEventListener("load", () => report("image-loaded"));
  listen(`${kind}-frame`, (e) => render(e.payload));
  invoke("overlay_ready", { kind }).then(render, () => render(null));
  report("page-loaded");
})();
