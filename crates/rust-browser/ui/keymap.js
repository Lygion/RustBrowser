// Shared keyboard map. Included in the browser chrome and injected into every
// page, so shortcuts work no matter where focus is. "mod" is Ctrl.
(function () {
  const MAP = {
    "mod+t": "new_tab", "mod+w": "close_tab", "mod+f4": "close_tab",
    "mod+shift+t": "reopen_tab",
    "mod+tab": "next_tab", "mod+pagedown": "next_tab",
    "mod+shift+tab": "prev_tab", "mod+pageup": "prev_tab",
    "mod+l": "focus_url", "alt+d": "focus_url", "f6": "focus_url",
    "mod+r": "reload", "f5": "reload", "mod+shift+r": "hard_reload", "mod+f5": "hard_reload",
    "alt+arrowleft": "back", "alt+arrowright": "forward", "mod+[": "back", "mod+]": "forward",
    "mod+k": "palette", "mod+shift+a": "palette",
    "mod+=": "zoom_in", "mod++": "zoom_in", "mod+-": "zoom_out", "mod+0": "zoom_reset",
    "f12": "devtools", "mod+shift+i": "devtools",
    "f11": "fullscreen",
    "mod+shift+p": "pin_tab",
    "mod+shift+u": "unload_background",
    "mod+shift+d": "duplicate_tab",
    "alt+home": "home",
    "mod+,": "options",
    "mod+h": "history",
    "mod+d": "bookmark", "mod+shift+o": "bookmarks", "mod+shift+b": "bookmarks_bar",
  };
  for (let i = 1; i <= 8; i++) MAP["mod+" + i] = "tab_" + i;
  MAP["mod+9"] = "tab_last";

  function combo(e) {
    let k = (e.key || "").toLowerCase();
    if (k === " ") k = "space";
    if (e.ctrlKey && e.code && e.code.startsWith("Digit")) k = e.code.slice(5);
    let s = "";
    if (e.ctrlKey) s += "mod+";
    if (e.altKey) s += "alt+";
    if (e.shiftKey && k !== "+") s += "shift+";
    return s + k;
  }

  // Returns true when the event was a browser shortcut (and was consumed).
  window.__rustbrowserKey = function (e) {
    if (e.isComposing) return false;
    const c = MAP[combo(e)];
    if (!c) return false;
    e.preventDefault();
    e.stopPropagation();
    window.ipc.postMessage(JSON.stringify({ t: "cmd", c }));
    return true;
  };
  window.__rustbrowserKeymap = MAP;
})();
