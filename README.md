# Rust Browser

*By Lygion*

A fast, lean, keyboard-driven desktop browser written in Rust.

Rust Browser is built around three priorities: **performance, low memory use, and
speed of use**. It is deliberately anti-bloat: no sidebar of messengers, no
news feed, no built-in VPN, no resource "limiter" dashboards. Just tabs, an
address bar, a quick switcher, and a browser that keeps memory down on its own.

![Rust Browser new tab page](docs/screenshot.png)

## Numbers (measured on a Windows 11 desktop, WebView2 159)

| | |
|---|---|
| Release binary | **3.8 MB**, including the ad-blocking engine |
| Window up | **~15 ms** after launch (shown once the UI has painted, ~280 ms) |
| Ad-block engine | loads in ~6 ms, ~3 µs per request check |
| 5 heavy sites open (YouTube, Reddit, BBC, GitHub, Wikipedia) | ~1.0 GB private memory, all engine processes included |
| Unloaded tab | **0 MB**: its web process is gone; URL and title kept |
| Restored session | tabs come back unloaded and cost nothing until visited |

## Architecture, and why

```
┌──────────── tao window (native) ─────────────┐
│  UI webview: tab strip, address bar, Ctrl+K  │  ~20 KB of HTML/JS, no framework
├──────────────────────────────────────────────┤
│  one webview per *loaded* tab (wry)          │  system engine:
│  unloaded tabs = just { url, title } in Rust │  WebView2 / WKWebView / WebKitGTK
└──────────────────────────────────────────────┘
```

* **System webview through [wry](https://github.com/tauri-apps/wry), not a
  bundled engine.** Shipping Chromium (CEF) means a 150 MB+ download and a
  second copy of an engine in memory. Using the OS engine (WebView2 on Windows,
  WKWebView on macOS, WebKitGTK on Linux) keeps the binary at ~1 MB, shares
  engine code pages with the OS, and gets security patches from OS updates.
  Servo was considered; it is not yet compatible enough for everyday sites.
* **Native Rust shell, tiny HTML UI.** Window, tab model, session, history and
  memory policy are all Rust. The tab bar is a single small HTML page with no
  framework, rendered without GPU compositing on Linux to keep its process small.
* **Memory is managed by unloading, not by throttling.** The most effective
  memory saving is to not keep pages alive that you aren't looking at. Rust Browser
  destroys the webview of background tabs that have been idle (default 10 min)
  and keeps at most 4 background tabs loaded (least recently used go first).
  Pinned tabs and the active tab are never unloaded. An unloaded tab keeps its
  URL and title (shown dimmed/italic) and reloads when you click it.
  `Ctrl+Shift+U` unloads every background tab immediately.
* **Platform logic is separate.** `browser-core` (tabs, address-bar parsing,
  history ranking, memory policy, settings) has no GUI dependency and is fully
  unit-tested.

```
crates/
  browser-core/   pure logic + tests
  rust-browser/   the app: window, webviews, UI (ui/*.html, ui/*.js)
```

## Windows (primary platform)

Rust Browser targets Windows 10/11 first. It uses the WebView2 runtime that ships
with Windows (the same engine as Edge), so there is nothing to install.

* **Prebuilt:** keep `RustBrowser.exe` and `WebView2Loader.dll` in the same
  folder and double-click `RustBrowser.exe`.
* **Build on Windows:** install Rust from <https://rustup.rs> (MSVC toolchain,
  with the "Desktop development with C++" build tools), then
  `cargo build --release`. The exe lands in `target\release\`, with
  `WebView2Loader.dll` next to it.
* **Cross-compile from Linux:** `rustup target add x86_64-pc-windows-gnu`,
  install `mingw-w64`, then `cargo build --release --target x86_64-pc-windows-gnu`.

Windows-only extras: background tabs are switched to WebView2's low-memory
mode (and the visible one too when the window is minimized), scrollbars and
form controls follow the dark/light theme, and Edge's built-in `Ctrl+F` find
bar works in every tab.

## Hardware acceleration

On by default. On Windows Rust Browser starts WebView2 with GPU rasterization,
zero-copy tile upload and GPU video decode, on top of WebView2's GPU
compositing, WebGL and canvas acceleration. If a driver misbehaves, turn it off:
`Ctrl+K` → "Hardware acceleration" (Rust Browser restarts in a second, tabs kept).
Setting: `"hardware_acceleration": true`.

## Site cache

Rust Browser keeps a cache of the sites you visit in a `cache` folder **next to
`RustBrowser.exe`** (or in the data folder if the exe's folder is read-only).
Every page, script, style, image and font is stored there. On a revisit the
engine asks the server only whether each file changed (ETag /
If-Modified-Since): unchanged files load from disk, only changed ones are
downloaded. Compiled JavaScript is cached as well, so revisited sites skip
script compilation too. When the cache is full, the least recently used
entries are dropped.

Choose its size from `Ctrl+K`: type `cache` to see usage and presets
(256 MB to 16 GB), or type an exact size such as `cache 3gb` or
`cache 750mb` and press Enter. "Clear site cache" empties it. Both restart
Rust Browser, which takes about a second and keeps your tabs. Settings:
`"cache_size_mb": 1024`, `"cache_dir": ""` (empty = next to the exe).

## Address bar prediction

As you type, the address bar completes the site you most likely mean, inline:
your most visited sites first, then a built-in list of popular sites. `Enter`
goes there, `Tab` or `→` accepts it and keeps typing, `Esc` drops it,
`Backspace` removes it. Matching runs locally on each keystroke: no network
request and nothing you type leaves the browser.

## Ad & tracker blocking (Shield)

Built in, on by default, written in Rust:

* **Engine:** Brave's open-source [adblock-rust](https://github.com/brave/adblock-rust)
  with **EasyList** (ads) and **EasyPrivacy** (trackers), the same lists
  uBlock Origin starts from. Lists are fetched from the EasyList project's
  GitHub on first start and refreshed every 4 days in the background (using
  the OS's built-in `curl`, so Rust Browser carries no HTTP/TLS library).
* **Cost:** the compiled engine loads from disk in ~6 ms; each request check
  takes ~3 µs. Blocked requests never reach the network, so pages load faster
  and use less memory.
* **Network blocking (Windows):** every request in every tab (scripts,
  images, frames, XHR/fetch, beacons, websockets) is checked before it leaves.
  The page itself is never blocked, only what it loads.
* **Ad boxes:** site-specific and generic cosmetic rules hide the empty slots
  ads leave behind.
* **Anti-tracking:** WebView2's tracking prevention (Balanced by default,
  Strict available), **Global Privacy Control** (`Sec-GPC: 1` header and
  `navigator.globalPrivacyControl`), and tracking parameters (`utm_*`,
  `fbclid`, `gclid`, `msclkid`, YouTube/Spotify `si`, ...) stripped from links
  before they load.
* **Shield button** in the toolbar shows how many ads and trackers were
  blocked on the page. Click it to allow ads on that site (remembered); click
  again to block them again. `Ctrl+K` has: turn blocking off everywhere,
  anti-tracking on/off, strict tracking prevention, update filter lists now.

Settings: `"block_ads"`, `"anti_tracking"`, `"tracking_prevention"`
(`basic` / `balanced` / `strict`), `"blocking_off_sites"`.

On macOS/Linux, network blocking is not wired up yet (it needs each engine's
own content-filter API); cosmetic hiding works there.

## Updates and releases

* Every change is committed to `main`; CI lints, tests and builds it. Nothing
  reaches users from `main`.
* A release is published **only when a version tag is pushed** (`v0.3.0`),
  after the owner approves that version. The Release workflow checks the tag
  matches `Cargo.toml`, builds `RustBrowser.exe` on Windows, and publishes it with
  its SHA-256.
* When Rust Browser opens it asks GitHub for the latest published release (in the
  background; it never delays startup). If it's newer, the toolbar shows
  **Update to vX**. Clicking it downloads the new exe, verifies the SHA-256,
  swaps it in and restarts with your tabs. A checksum mismatch installs
  nothing. `Ctrl+K` → "Check for Rust Browser updates" checks on demand.
* Settings: `"check_for_updates": true`, `"update_repo": ""` (empty = the repo
  the build came from, set by `RUSTBROWSER_UPDATE_REPO` at build time).

Every release needs a section in [CHANGELOG.md](CHANGELOG.md) (`## 0.3.0 - date`).
The release workflow refuses to publish without one, and uses it as the
release notes. Rust Browser shows that changelog **before** an update (clicking
"Update to vX" opens it, with *Update and restart* / *Later*) and **after**
one (a "What's new" pop-up on the first start of the new version).
`Ctrl+K` → "Changelog / what's new" shows it any time.

To release: bump `version` in `Cargo.toml`, add its CHANGELOG section and
commit to `main`. Then the owner publishes it: GitHub → **Actions** →
**Release** → **Run workflow** (or pushes a `v0.3.0` tag).

## Run it (other platforms)

Needs Rust 1.85+ (edition 2024).

* **Windows 10/11:** WebView2 runtime is preinstalled on current Windows.
* **macOS:** nothing extra.
* **Linux:** `sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev`
  (Fedora: `webkit2gtk4.1-devel gtk3-devel`).

```sh
cargo run --release              # opens your last session or a new tab
cargo run --release -- github.com   # open URLs or searches directly
cargo test                       # core unit tests
```

Linux note: on some NVIDIA setups WebKitGTK shows blank pages; run with
`WEBKIT_DISABLE_DMABUF_RENDERER=1`.

## Keyboard (Cmd instead of Ctrl on macOS)

Shortcuts work wherever focus is: in the bar or inside a page.

| Keys | Action |
|---|---|
| `Ctrl+K` | Quick switcher: open tabs, history, commands, or type a URL/search |
| `Ctrl+L` / `Alt+D` / `F6` | Address bar |
| `Ctrl+T` / `Ctrl+W` | New tab / close tab |
| `Ctrl+Shift+T` | Reopen closed tab (last 25) |
| `Ctrl+Tab` / `Ctrl+Shift+Tab` | Next / previous tab |
| `Ctrl+1`…`8`, `Ctrl+9` | Go to tab N / last tab |
| `Alt+←` / `Alt+→`, mouse back/forward | Back / forward |
| `Ctrl+R` / `F5` | Reload |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Zoom in / out / reset (per tab) |
| `Ctrl+Shift+P` | Pin / unpin tab (or double-click a pinned tab; hover it for ×) |
| `Ctrl+Shift+D` | Duplicate tab |
| `Ctrl+Shift+U` | Unload all background tabs |
| `F11` | Fullscreen (hides the bar) |
| `F12` | Developer tools |

Mouse: × or middle-click closes a tab (closing the last tab closes the window), drag tabs to reorder, double-click the empty tab strip for a new tab.

## Settings

`Ctrl+K` → "Open settings file". Stored as JSON in your data directory
(`~/.local/share/RustBrowser`, `%APPDATA%\RustBrowser`, `~/Library/Application Support/RustBrowser`):

```json
{
  "search_url": "https://duckduckgo.com/?q={}",
  "restore_session": true,
  "unload_idle_minutes": 10,
  "max_loaded_background_tabs": 4,
  "accent": "#4fd1c5",
  "theme": "dark",
  "speed_dial": [["GitHub", "https://github.com"]]
}
```

Set `unload_idle_minutes` or `max_loaded_background_tabs` to `0` to disable that rule.

## Roadmap

Kept in priority order, and each item has to earn its place against the
anti-bloat goal.

1. **Find in page** on macOS/Linux (Windows already has it) and **downloads** (save-to-folder with a small
   status chip, no download manager window).
2. **Shield on macOS/Linux** via WKContentRuleList / WebKit content filters,
   plus scriptlet injection for YouTube-style in-player ads.
3. **Address bar suggestions** inline (history + open tabs), reusing the
   quick-switcher ranking.
4. **Engine-level memory hints**: WebView2 `TrySuspend` for background tabs
   (low-memory mode is already on); WebKit memory-pressure settings
   on Linux/macOS; per-tab memory readout in the tab tooltip.
5. **Private windows** (`Ctrl+Shift+N`, incognito context) and multiple windows.
6. **Tab hibernation snapshots**: keep scroll position and form state when a
   tab is unloaded.
7. **Settings page** (`rustbrowser://settings`) instead of the JSON file; keybinding
   remapping.
8. Packaged releases: signed MSI/MSIX, DMG, AppImage/Flatpak; auto-update.
9. Long term: evaluate Servo as an optional engine once it handles everyday
   sites, for a pure-Rust stack.

## License

MIT OR Apache-2.0
