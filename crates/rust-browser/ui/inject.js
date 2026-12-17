// Injected into every page: forwards mouse back/forward. (Keyboard shortcuts
// are read from real key presses by the browser, not by page scripts.)
window.addEventListener("mouseup", (e) => {
  if (e.button === 3 || e.button === 4) {
    e.preventDefault();
    window.ipc.postMessage(JSON.stringify({ t: "cmd", c: e.button === 3 ? "back" : "forward" }));
  }
}, true);
// A click in the page closes the Bitwarden pop-up (set while open).
window.addEventListener("pointerdown", () => {
  if (window.__rbPop) { window.__rbPop = false; window.ipc.postMessage('{"t":"pop_close"}'); }
}, true);
