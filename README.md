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
│  unloaded tabs = just { url, title } in Rust │  WebView2 (ships with Windows)
└──────────────────────────────────────────────┘
```

* **System webview through [wry](https://github.com/tauri-apps/wry), not a
  bundled engine.** Shipping Chromium (CEF) means a 150 MB+ download and a
  second copy of an engine in memory. Using WebView2, which ships with
  Windows, keeps the binary at ~1 MB, shares engine code pages with Edge and
  Windows, and gets security patches from Windows/Edge updates.
  Servo was considered; it is not yet compatible enough for everyday sites.
* **Native Rust shell, tiny HTML UI.** Window, tab model, session, history and
  memory policy are all Rust. The tab bar is a single small HTML page with no
  framework.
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

## Install

Rust Browser runs on Windows 10/11 (x64). It uses the WebView2 runtime that
ships with Windows (the same engine as Edge).

* **Installer (recommended):** download
  [`RustBrowser-Setup.exe`](https://github.com/Lygion/RustBrowser/releases/latest/download/RustBrowser-Setup.exe)
  and run it. It installs for your user only, no admin prompt, into
  `%LOCALAPPDATA%\Programs\Rust Browser`, with a Start menu shortcut and an
  uninstaller in Settings > Apps. The installed browser updates itself from
  GitHub releases.
* **Portable:** download `RustBrowser.exe` from Releases and double-click it.
  It updates itself the same way.

### Setup types: standalone, client, server

The installer's "Setup type" page offers three setups:

| Setup | What it does |
|---|---|
| **Standalone** (default) | The normal browser. Nothing is reported anywhere. |
| **Client** | Reports every page it loads to a Rust Browser server (address + access key). Unsent visits wait in an outbox until the server is reachable. A **Managed** badge in the toolbar tells the person using it. |
| **Server** | Runs `RustBrowser.exe --server` at sign-in (no window): a collector on port 8787 that accepts reports carrying the access key, and a dashboard at `http://127.0.0.1:8787/` (this PC only) listing clients, online status and searchable history. |

The choice is saved in `mode.json` next to the exe; updates keep it. History
received by the server is stored in `%APPDATA%\RustBrowser\server\visits.jsonl`.
Traffic is plain HTTP, so use it on a trusted local network.

Silent installs for rolling out to many PCs:

```bat
RustBrowser-Setup.exe /VERYSILENT /MODE=server /PORT=8787 /KEY=yourkey123 /FIREWALL=1
RustBrowser-Setup.exe /VERYSILENT /MODE=client /SERVER=192.168.1.20 /KEY=yourkey123
```
* **Build on Windows:** install Rust from <https://rustup.rs> (MSVC toolchain,
  with the "Desktop development with C++" build tools), then
  `cargo build --release`. The exe lands in `target\release\`; the MSVC
  build links WebView2 statically, so it is a single file.
* **Cross-compile from Linux:** `rustup target add x86_64-pc-windows-gnu`,
  install `mingw-w64`, then `cargo build --release --target x86_64-pc-windows-gnu`.
* **Build the installer:** install [Inno Setup 6](https://jrsoftware.org/isinfo.php),
  then after the release build run `iscc /DAppVersion=0.4.0 installer\RustBrowser.iss`.
  It writes `dist\RustBrowser-Setup.exe`. Releases build it automatically.

Background tabs are switched to WebView2's low-memory mode (and the visible
one too when the window is minimized), scrollbars and form controls follow
the dark/light theme, and Edge's built-in `Ctrl+F` find bar works in every tab.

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

## Developing

Needs Rust 1.85+ (edition 2024). Rust Browser is **Windows-only** (Windows
10/11, x64); building the app for any other target stops with a compile error.
The platform-independent core (`crates/browser-core`) builds and tests anywhere.

```sh
cargo run --release                 # opens your last session or a new tab
cargo run --release -- github.com   # open URLs or searches directly
cargo test                          # unit tests
cargo test -p browser-core          # core tests only (any OS)
```

## Keyboard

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

1. **Downloads**: save-to-folder with a small status chip, no download
   manager window.
2. **Scriptlet injection** for YouTube-style in-player ads.
3. **Per-tab memory readout** in the tab tooltip.
4. **Installer-free portable mode** switch (profile next to the exe).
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
