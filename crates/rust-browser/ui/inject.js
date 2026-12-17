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
// Middle-click or Ctrl+click on a link: tell the browser, so the new tab
// opens in the background like in other browsers.
(function () {
  const bg = (e) => {
    const a = e.target.closest && e.target.closest("a[href]");
    if (a && (e.button === 1 || (e.button === 0 && (e.ctrlKey || e.metaKey)))) window.ipc.postMessage('{"t":"bg_link"}');
  };
  window.addEventListener("auxclick", bg, true);
  window.addEventListener("click", bg, true);
  window.addEventListener("mousedown", (e) => { if (e.button === 1) bg(e); }, true);
})();
