// Injected into every page: forwards browser shortcuts and mouse back/forward.
window.addEventListener("keydown", (e) => window.__rustbrowserKey(e), true);
window.addEventListener("mouseup", (e) => {
  if (e.button === 3 || e.button === 4) {
    e.preventDefault();
    window.ipc.postMessage(JSON.stringify({ t: "cmd", c: e.button === 3 ? "back" : "forward" }));
  }
}, true);
// A click or Escape in the page closes the Bitwarden pop-up (set while open).
window.addEventListener("pointerdown", () => {
  if (window.__rbPop) { window.__rbPop = false; window.ipc.postMessage('{"t":"pop_close"}'); }
}, true);
window.addEventListener("keydown", (e) => {
  if (e.key === "Escape" && window.__rbPop) { window.__rbPop = false; window.ipc.postMessage('{"t":"pop_close"}'); }
}, true);
