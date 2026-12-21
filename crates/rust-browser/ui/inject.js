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
// Link check: pointing at a link asks the browser whether it is what it
// says (the check runs in the browser, on this computer). Disguised or
// dangerous links get a warning next to them, and a dangerous one needs a
// second click to open.
(function () {
  if (window.top !== window || window.__rbLinkVerdict) return;
  let n = 0, timer = 0, cur = null, box = null, root = null;
  const seen = new Map(); // href|text -> verdict
  const ok = new Set();   // dangerous links the user chose to open
  const key = (a) => a.href + "|" + (a.innerText || "").slice(0, 300);
  function ui() {
    if (box) return;
    box = document.createElement("rb-link-check");
    box.style.cssText = "all:initial;position:fixed;z-index:2147483647;left:0;top:0;display:none";
    root = box.attachShadow({ mode: "closed" });
    root.innerHTML = `<style>
      .c{font:13px/1.45 "Segoe UI",system-ui,sans-serif;max-width:380px;border-radius:10px;padding:10px 12px;box-shadow:0 8px 28px rgba(0,0,0,.35);color:#1b1b1f;background:#fff8e6;border:1px solid #f0b429}
      .c.danger{background:#fff0f0;border-color:#e5484d}
      .h{font-weight:700;display:flex;gap:6px;align-items:center;margin-bottom:4px}
      .h i{font-style:normal;width:18px;height:18px;border-radius:50%;display:grid;place-items:center;color:#fff;font-size:12px;background:#d9900b;flex:none}
      .danger .h i{background:#e5484d}
      .to{color:#55555c;margin-bottom:4px;word-break:break-all}.to b{color:#1b1b1f}
      ul{margin:4px 0 0;padding-left:18px}li{margin:2px 0}
      .k{margin-top:8px;display:none;gap:8px}.k.on{display:flex}
      button{font:inherit;font-size:12px;border-radius:7px;padding:5px 10px;cursor:pointer;border:1px solid #c9c9d0;background:#fff;color:#1b1b1f}
      button.p{background:#e5484d;border-color:#e5484d;color:#fff}
    </style><div class="c"><div class="h"><i>!</i><span class="t"></span></div><div class="to"></div><ul></ul>
      <div class="k"><button class="s">Don't open</button><button class="p">Open anyway</button></div></div>`;
    root.querySelector(".s").addEventListener("click", hide);
    root.querySelector(".p").addEventListener("click", () => {
      const a = cur; hide();
      if (a) { ok.add(key(a)); a.click(); }
    });
    (document.body || document.documentElement).appendChild(box);
  }
  function show(a, v, asking) {
    ui();
    const c = root.querySelector(".c");
    c.className = "c " + v.level;
    root.querySelector(".t").textContent = asking ? "Open this link?" : v.level === "danger" ? "This link looks dangerous" : "Check this link";
    const to = root.querySelector(".to"); to.textContent = "Opens: ";
    const i = v.host.lastIndexOf(v.site);
    if (i >= 0 && v.site) { to.append(v.host.slice(0, i)); const b = document.createElement("b"); b.textContent = v.site; to.append(b, v.host.slice(i + v.site.length)); }
    else to.append(v.host);
    const ul = root.querySelector("ul"); ul.textContent = "";
    for (const r of v.reasons) { const li = document.createElement("li"); li.textContent = r; ul.append(li); }
    root.querySelector(".k").classList.toggle("on", !!asking);
    if (!box.isConnected) (document.body || document.documentElement).appendChild(box);
    box.style.display = "block";
    const r = a.getBoundingClientRect(), w = Math.min(380, innerWidth - 16);
    const h = c.offsetHeight;
    box.style.left = Math.max(8, Math.min(r.left, innerWidth - w - 8)) + "px";
    box.style.top = (r.bottom + h + 12 < innerHeight ? r.bottom + 6 : Math.max(8, r.top - h - 6)) + "px";
    box.dataset.asking = asking ? "1" : "";
  }
  function hide() { if (box) { box.style.display = "none"; box.dataset.asking = ""; } cur = null; }
  Object.defineProperty(window, "__rbLinkVerdict", {
    value: (id, v) => {
      if (!cur || id !== n) return;
      seen.set(key(cur), v);
      if (v.level !== "safe") show(cur, v, false);
    },
    writable: false, configurable: false,
  });
  document.addEventListener("mouseover", (e) => {
    const a = e.target.closest && e.target.closest("a[href]");
    if (box && box.dataset.asking) return;
    if (!a) { if (cur && !(e.composedPath && e.composedPath().includes(box))) hide(); return; }
    if (a === cur) return;
    if (!/^https?:/i.test(a.href)) { hide(); return; }
    hide(); cur = a;
    clearTimeout(timer);
    const v = seen.get(key(a));
    if (v) { if (v.level !== "safe") show(a, v, false); return; }
    timer = setTimeout(() => {
      if (cur !== a) return;
      window.ipc.postMessage(JSON.stringify({ t: "link", n: ++n, href: a.href, text: (a.innerText || a.title || a.getAttribute("aria-label") || "").slice(0, 300) }));
    }, 120);
  }, true);
  // A dangerous link needs a second, deliberate click.
  const stop = (e) => {
    const a = e.target.closest && e.target.closest("a[href]");
    if (!a) return;
    const v = seen.get(key(a));
    if (v && v.level === "danger" && !ok.has(key(a))) {
      e.preventDefault(); e.stopImmediatePropagation();
      cur = a; show(a, v, true);
    }
  };
  document.addEventListener("click", stop, true);
  document.addEventListener("auxclick", stop, true);
  addEventListener("scroll", () => { if (box && !box.dataset.asking) hide(); }, true);
})();
// Remember where a song or video is (every few seconds, and on pause or
// seek), so if the tab is put to sleep it continues from the same spot.
(function () {
  if (window.top !== window) return;
  let last = 0;
  const report = (e) => {
    const m = e.target;
    if (!(m instanceof HTMLMediaElement) || !(m.duration > 30) || !isFinite(m.currentTime)) return;
    const now = Date.now();
    if (e.type === "timeupdate" && now - last < 5000) return;
    last = now;
    const t = e.type === "ended" ? 0 : Math.floor(m.currentTime);
    window.ipc.postMessage(JSON.stringify({ t: "media", url: location.href, time: t }));
  };
  for (const ev of ["timeupdate", "pause", "seeked", "ended"]) document.addEventListener(ev, report, true);
})();
// Camera / microphone in use: tell the browser, so the tab shows a red dot.
(function () {
  if (window.top !== window || !navigator.mediaDevices || !navigator.mediaDevices.getUserMedia) return;
  const md = navigator.mediaDevices, orig = md.getUserMedia.bind(md);
  const tracks = new Set();
  let last = 0, timer = 0;
  const check = () => {
    let c = 0;
    for (const t of tracks) {
      if (t.readyState !== "live") { tracks.delete(t); continue; }
      c |= t.kind === "video" ? 1 : 2;
    }
    if (c !== last) { last = c; window.ipc.postMessage(JSON.stringify({ t: "capture", c })); }
    if (!tracks.size) { clearInterval(timer); timer = 0; }
  };
  md.getUserMedia = function (constraints) {
    return orig(constraints).then((s) => {
      for (const t of s.getTracks()) { tracks.add(t); t.addEventListener("ended", check); }
      if (!timer) timer = setInterval(check, 1000);
      check();
      return s;
    });
  };
  const stop = MediaStreamTrack.prototype.stop;
  MediaStreamTrack.prototype.stop = function () { stop.call(this); if (tracks.has(this)) setTimeout(check, 0); };
  addEventListener("pagehide", () => { if (last) { last = 0; window.ipc.postMessage('{"t":"capture","c":0}'); } });
})();
