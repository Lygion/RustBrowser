// Injected into every page: forwards browser shortcuts and mouse back/forward.
window.addEventListener("keydown", (e) => window.__rustbrowserKey(e), true);
window.addEventListener("mouseup", (e) => {
  if (e.button === 3 || e.button === 4) {
    e.preventDefault();
    window.ipc.postMessage(JSON.stringify({ t: "cmd", c: e.button === 3 ? "back" : "forward" }));
  }
}, true);
