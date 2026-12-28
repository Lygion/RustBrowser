# Changelog

Every release has a section here. The release workflow refuses to publish a
version without one, and Rust Browser shows it before and after updating.

## 0.9.18 - 2026-12-28

### Fixed
- **Bitwarden's unlock page stays open.** After clicking "Unlock account" the page showed for a moment and vanished, while the Bitwarden button stayed lit. Bitwarden resizes its unlock window as it opens, and that moved the page out of its panel and off the browser. It's now kept in place.
- When Bitwarden closes its own panel (after unlocking, for example), the toolbar button no longer stays lit.

## 0.9.17 - 2026-12-28

### Fixed
- **Bitwarden's "Unlock account" button works.** Clicking it in a page's autofill menu opened a broken tab with a `chrome-extension://` address. Pages that Bitwarden opens in a window of their own now open in the Bitwarden panel under the toolbar button, where you can unlock and go straight back to filling in.

## 0.9.16 - 2026-12-28

### New
- **Drag a tab out into its own window.** Drag a tab off the tab strip, onto the page or outside the browser, and it opens in a new window where you let go. The page comes along as it was (still playing, still scrolled, still signed in), with nothing reloaded.
  - Drag a tab onto another window's tab strip to move it there. A window whose last tab leaves closes.
  - Closing a window closes only that window. The browser quits when the last one closes.
  - Every window and its tabs come back the next time you start the browser.

## 0.9.15 - 2026-12-26

### Fixed
- **Finished downloads no longer stay stuck at 0%.** A download reports its progress through the tab it started in. When that tab was closed (often the blank tab a download link opens), the updates stopped, so a finished file still showed 0% and couldn't be opened from the downloads menu. Downloads are now checked every second until they finish, and once the file is complete it shows as done, ready to open or show in its folder.
- Clicking a download that's still in progress opens its folder.

## 0.9.14 - 2026-12-22

### Faster
- **Sites where blocking is off now load at full speed.** The ad blocker looks at every request a page makes, and in a timing test on Windows that sometimes held up page loads (once by about 4 seconds, against a quarter of a second without it). It now steps aside completely on any site where you've turned blocking off: click the shield to turn it off for a site you trust, like your own web apps.

### Fixed
- **Downloads asking twice, take two.** Some pages start the same download a second time right after the first, so the Save dialog came back and offered to save a copy ("name (1).gif"). A repeat of the same file within a few seconds of the first is now ignored.

## 0.9.13 - 2026-12-21

### New
- **Glass themes.** Two new themes inspired by the rounded glass look of the latest iPhone software, with the tabs and toolbar as frosted, see-through rounded capsules. The new-tab page, Bookmarks, History, Options and the drop-down menus match them. Pick one under Options > Theme:
  - **Glass:** neutral frosted glass in soft greys.
  - **Glass (colourful):** the same glass over a purple, teal and pink colour wash.

- **Site permissions.** You now decide which sites can use your camera, microphone, location, notifications and more:
  - When a site asks, a prompt under the address bar says what it wants. Allow or Block is remembered for that site. Closing the prompt blocks it just this once.
  - Click the lock at the left of the address bar to see and change the current site's permissions (Ask, Allow or Block), or reset them.
  - Options has a new **Site permissions** section listing every site you've allowed or blocked, with Reset buttons.
  - A tab using your camera or microphone shows a red dot on its icon.
  - Only the tab you're looking at can ask. A background tab asking is blocked this once.

### Fixed
- The "Bring your bookmarks over" card on the new-tab page showed even when there was nothing to import, and came back after clicking No thanks.
- **Downloads no longer ask twice or save the file twice.** When a download link opened in a new tab (as many sites and email attachments do), the new tab stayed blank, as it should. But the browser mistook that blank tab for a page that had failed to load and loaded the link again, which started the same download a second time.

## 0.9.12 - 2026-12-20

### New
- **Import bookmarks from other browsers.** Rust Browser can bring over your bookmarks from Chrome, Edge, Brave, Opera, Opera GX, Vivaldi and Firefox, or from a bookmarks file you exported (.html).
  - On the Bookmarks page, click **Import bookmarks…**, then pick a browser or profile from the list, or choose an exported file.
  - The first time you open a new tab after installing, if another browser with bookmarks is found, a small card offers to import them. Click **No thanks** and it won't ask again.
  - Bookmarks you already have aren't added twice. Folders are flattened into your bookmarks list.
  - Firefox bookmarks come from the backup Firefox saves each day, so very recent changes there may be missing.

## 0.9.11 - 2026-12-20

### Faster
- **Sleeping tabs wake up sooner, without a blank screen.** Clicking a tab that was asleep to save memory used to clear the page area and freeze the tab bar while the browser started up a page view for it, which can take up to a second, and only then load the page. Now:
  - Resting the mouse on a sleeping tab starts waking it in the background, so it's mostly ready by the time you click. If you don't click it within 20 seconds, it goes back to sleep.
  - The tab you click is highlighted straight away, and the page you were on stays on screen until the woken tab is ready to show, instead of a blank area.

## 0.9.10 - 2026-12-20

### Fixed
- **Sites that load forever or come up half-drawn.** Sometimes a site you use a lot, like Gmail, kept loading and showed up without its icons, pictures or profile photos. This is a known bug in Microsoft's WebView2 engine: when a browser checks page requests (as Rust Browser's ad blocker does), a site's background helper (its "service worker") can get stuck while starting, and everything it should deliver waits forever. Rust Browser now notices a page that's still loading after 8 seconds, finds a helper that's stuck starting and restarts it, so the page finishes loading.

## 0.9.9 - 2026-12-20

### New
- **Pick folders instead of typing them.** In Options, the download folder and the site cache folder now have a Browse button that opens Windows' folder picker. You can still type or paste a path if you prefer.

### Fixed
- **No more blank page when you press Back in a new tab.** A tab opened with a middle-click (or any new tab) let you go Back to an empty page. That page came from the spare page view that makes new tabs open faster. It no longer leaves anything in the tab's history.

## 0.9.8 - 2026-12-19

### New
- **More bookmarks drop-down.** When the bookmarks bar is full, the bookmarks that don't fit go into a » button at the end of the bar. Click it to see and open the rest. The bar adjusts as you resize the window.

### Fixed
- **Music and videos continue where they were after a tab sleeps.** When a background tab was put to sleep to save memory, waking it reloaded the page and the song or video started from the beginning (for example YouTube Music). Rust Browser now remembers where it was and puts the player back at that spot, paused, when you return. It's remembered across restarts too.

## 0.9.7 - 2026-12-19

### New
- **Mute tabs from the tab bar.** A tab that's playing sound shows a speaker icon. Click it to mute that tab, and click it again to unmute. A muted tab keeps a crossed-out speaker so you can find it later. You can also mute or unmute from the tab's right-click menu.
- **Links are checked before you open them.** Point at a link and, if it's disguised, a warning appears next to it saying where it really goes and why it looks wrong. For example, an email button that says "Accept Google Calendar invitation" but opens google-invites.com. Rust Browser also spots addresses that copy a brand name, `google.com@other-site` tricks, look-alike letters, bare number addresses and short links that hide where they go, and it reads through Gmail and Outlook link wrappers. A dangerous link needs a second click to open. Known phishing and malware sites, from the free malware-filter lists used by uBlock Origin and updated daily, are stopped with a warning page. Everything is checked on your computer: the links you point at aren't sent anywhere. It's on by default, in Options → Privacy.
- **Updates are checked every hour.** Besides checking when it opens, Rust Browser now looks for a new version every hour while it's running, so you see the update button soon after a release. Updates are still installed only when you click Update, and you can turn the check off in Options → Updates.

## 0.9.6 - 2026-12-19

### Fixed
- **Make default now opens Windows' Default apps page.** In 0.9.5 the button in Options opened your Documents folder instead.

### Lighter
- **Back to the memory use from before 0.9.3.** The spare page view that makes new tabs open faster used to stay open all the time, which cost about 40 MB. It now uses as little memory as Windows allows while it waits. It closes after a minute if nothing uses it, and it's made again when you move the mouse to the tabs or start typing a site. With the same three sites open, Rust Browser now uses 506 MB in total, compared with 558 MB in 0.9.5 and 515 MB in 0.9.1.

## 0.9.5 - 2026-12-19

### New
- **Downloads.** Every download now asks where to save it, in Windows' Save As window, where you can pick the folder and file name. A downloads button appears in the toolbar with a progress ring while files download. Click it to see recent downloads, open a finished file, show it in its folder, cancel one in progress, or open your downloads folder. In Options → Downloads you can turn off the question and pick a default folder instead.
- **Set Rust Browser as your default browser.** Options → General → Default browser has a Make default button. Windows only lets you change the default yourself, so it opens Windows' Default apps page on Rust Browser, where you click Set default. Once it's set, links from other apps (mail, chat, documents) and .html files open in Rust Browser.
- **Links open in your existing window.** Starting Rust Browser while it's already open, or clicking a link in another app, now opens a new tab in the window you have and brings it forward, instead of starting a second browser. Your tabs from last time are kept too.

### Fixed
- **Typing in a new tab is no longer interrupted.** About a second after opening a new tab, the browser prepared its spare page view in the background, and that view took the keyboard focus, so you had to click the address bar again. Page views are now never focused when they're created.

## 0.9.4 - 2026-12-18

### Faster
- **Your favourite sites open instantly from a new tab.** When you type a site you visit often into a new tab's address bar, Rust Browser starts loading it in the background (silently, with ad blocking) while you finish typing. Press Enter and the ready page appears straight away. If you don't open it, it's dropped after 10 seconds. This only happens for your own frequently visited sites, and never in privacy mode.
- **Connections are opened ahead of time.** Rust Browser now opens the secure connection to your most visited sites, and to the site you're typing, before you go there, so the first page load skips that handshake.

## 0.9.3 - 2026-12-18

### Faster
- **New tabs open faster.** Like Chrome and Edge, Rust Browser now keeps one spare, empty page view ready in the background. The next tab you open, or the next sleeping tab you click, uses it straight away instead of waiting for the engine to set up a new one. A new spare is prepared a moment later, when the browser is idle.

## 0.9.2 - 2026-12-18

### New
- **The window reopens where you left it.** Rust Browser remembers the window's position, size, monitor and whether it was maximized, and opens the same way next time. If that monitor isn't connected any more, it opens on your main screen at the same size (shrunk to fit if needed). This is remembered in privacy mode too, since it says nothing about your browsing.

### Faster
- **Ad-heavy pages load more smoothly.** The toolbar's blocked-ads counter used to update for every single blocked request, which competed with the page for the browser's attention while it loaded. It now updates at most four times a second.

## 0.9.1 - 2026-12-18

### Changed
- **Middle-click and Ctrl+click open links in the background.** The new tab appears next to the current one, asleep (it uses no memory until you click it), and you stay where you are. Several links opened from the same page line up in the order you clicked them. This also applies to the bookmarks bar, the Bookmarks page and the History page.

### Fixed
- **The tab you were on loads when the browser starts.** After reopening the browser, the selected tab (for example a YouTube video) could stay blank, and Reload cleared the address bar. Its first load could be cancelled while the engine was still starting up. Now a blank first load is retried, Bitwarden is added a moment after startup instead of during it, Reload on a blank tab loads its address, and the address bar never goes empty.

## 0.9.0 - 2026-12-18

### New
- **Tab islands.** Group tabs into named, coloured islands. Right-click a tab → "Add tab to new tab island" (or add it to an existing one), or drag a tab onto an island's label. Links you open from a tab in an island join it. Click the island's label to rename it, pick a colour, open a new tab in it, save its tabs as bookmarks, collapse it, close the whole island, or jump to one of its tabs. Double-click the label to collapse or expand it. Islands are kept with your tabs between sessions.
- **Tab right-click menu:** tab islands, pin or unpin, duplicate and close.
- **New-tab shortcuts follow your favourite sites.** The shortcuts on the new-tab page now show the sites you visit most, topped up with GitHub, YouTube, Reddit and Wikipedia while you're still getting started. In privacy mode, which forgets history, they stay on the defaults.

## 0.8.1 - 2026-12-18

### Security
- **Websites can no longer trigger browser commands.** Keyboard shortcuts used to be read by a script inside each page, which meant a website could also send those commands itself, for example to turn off ad blocking, clear your history or restart the browser. Shortcuts are now read from your real key presses by the browser, before the page sees them, and a website can only send "back" and "forward" (for the mouse side buttons).
- **The browser's own pages are checked.** Options, History, Bookmarks, the new-tab page and the toolbar only accept messages that come from the browser's own page in that tab, never from a website, and the toolbar can't be navigated away.

## 0.8.0 - 2026-12-17

### New
- **Bitwarden password manager, built in.** Rust Browser installs the official Bitwarden extension on first start. Sign in with your Bitwarden account from the lock button in the toolbar; Bitwarden then offers your logins in sign-in fields, asks to save new ones, generates passwords and opens your vault, as it does in Chrome or Edge. Turn it off, or get the latest Bitwarden, in Options → Passwords.

### Changed
- **Privacy mode is now off by default** for new installs, so history and open tabs are kept between sessions. Turn it on in Options → Privacy. If you already use Rust Browser, your current choice is kept.

### Fixed
- **Sponsored posts in the YouTube feed are hidden.** One unsupported rule in the filter lists made the browser ignore every hiding rule for the page, so ad cards like "Sponsored" in the home feed stayed visible. Each rule now stands on its own. This also hides more ads on other sites.
- **The address bar follows the page.** Sites that change their address without loading a new page (most modern web apps, and links to a section of a page) now update the address bar, history and bookmarks star as you click around.

## 0.7.0 - 2026-12-17

### New
- **Bookmarks.** Click the star in the address bar or press `Ctrl+D` to bookmark a page (again to remove it). Bookmarks appear in a **bookmarks bar** under the toolbar; show or hide it with `Ctrl+Shift+B` or in Options. The **Bookmarks page** (`Ctrl+Shift+O`, or "All bookmarks" on the bar) lets you search, rename, delete and drag to reorder. Bookmarks also show up when you search with `Ctrl+K`.
- **See everything new after an update.** If you skip versions, the update pop-up and the "What's new" screen now show the changes for every version between the one you had and the new one, not just the latest.

### Fixed
- **YouTube ads are blocked.** Video ads on YouTube come from the same servers as the videos, so blocking addresses wasn't enough. Rust Browser now also uses the uBlock Origin filter lists and their page scripts, which remove the ads from YouTube's player data before the page uses it. These run before the site's own code on every page load. Filter lists now refresh daily instead of weekly.
- Ad and tracker blocking now also applies to the very first page a new tab loads.

## 0.6.0 - 2026-12-17

### New
- **Feedback button.** A speech-bubble button next to minimize, maximize and close lets you **report a bug** or **suggest something**. Write a summary and details, then "Continue on GitHub" opens a filled-in issue on the Rust Browser repository (labelled bug or enhancement) for you to check and submit. Version and setup type are added unless you untick it; no history or personal data is sent.
- **History page.** `Ctrl+H`, or `Ctrl+K` → "History": everything you've visited, newest first and grouped by day, with search. Click to open (`Ctrl`+click or middle-click for a new tab), remove single pages with ×, or clear it all. In privacy mode it shows a reminder that history is forgotten on close.

### Faster
- **Sites are looked up while you type.** When the address bar predicts a site, its address is resolved in the background, so the DNS wait is already done when you press Enter. Your most visited sites are looked up the same way when the browser starts.
- **The window appears instantly** in your theme colour while the engine starts inside it, instead of staying hidden until everything is ready.
- **HTTP/3 (QUIC)** is switched on explicitly for sites that support it.

## 0.5.0 - 2026-12-17

### New
- **Options page.** Every setting in one place: click the gear in the toolbar, press `Ctrl+,`, or `Ctrl+K` → "Options". Privacy, search engine, theme and accent colour, hardware acceleration, site cache size and folder, tab unloading, ad and tracker blocking (including the list of sites where it's off), updates and your setup type. Settings that need a restart say so, and a "Restart now" button appears.
- **Privacy mode (Standalone), on by default.** When the browser closes, your history and open tabs are forgotten and it starts fresh next time. Optional: also clear cookies and site data on close (signs you out of sites; the site cache is kept). Restarts the browser does itself, such as applying a setting or an update, keep your tabs. Client and Server setups keep their normal history.
- **Tabs in the title bar.** Tabs now sit on the same row as minimize, maximize and close. Drag empty space in that row to move the window, double-click it to maximize, and drag the edges to resize (snap layouts still work).

### Changed
- Because privacy mode starts on, the first start of 0.5.0 clears your saved history and tabs. Turn privacy mode off in Options to keep them from then on.
- Double-clicking empty space next to the tabs now maximizes the window (it used to open a new tab; use `+` or `Ctrl+T`).

## 0.4.0 - 2026-12-17

### New
- **Windows installer.** Download `RustBrowser-Setup.exe` from the release and run it. It installs for your user only (no admin prompt) into `%LOCALAPPDATA%\Programs\Rust Browser`, adds a Start menu shortcut (and a desktop one if you tick it), and shows up in Settings > Apps with an uninstaller.
- **Updates keep working once installed.** The installed browser updates itself from GitHub releases like before, and the version shown in Settings > Apps follows along.
- Uninstalling asks whether to also delete your tabs, history and settings (it keeps them unless you say yes).
- **Setup types in the installer.** Pick one on the "Setup type" page:
  - **Standalone browser** (default): the normal browser. Nothing is reported anywhere.
  - **Client**: enter a server's IP address and access key. Every page this browser visits is sent to that server (kept and sent later if the server is offline). A **Managed** badge in the toolbar shows that history is being reported and whether the server is connected.
  - **Server**: this PC runs a small background collector (starts at sign-in, no window) and a **dashboard** that lists each client PC and user, shows whether it is online, and lets you browse and search its history. The installer shows the access key to give clients and can open the port in Windows Firewall. The dashboard only opens on the server PC. `Ctrl+K` → "Server dashboard", or the Start menu shortcut.

## 0.3.0 - 2026-12-17

### New
- **Renamed to Rust Browser, by Lygion.** New name, new-tab title and app icon. Your tabs, history, settings and logins move over automatically.
- **Changelog pop-up.** When an update is available, clicking "Update to vX" first shows what's new in that version, with **Update and restart** or **Later**.
- **What's new after updating.** The first time a new version opens, it shows its changelog once.
- **Changelog any time:** `Ctrl+K` → "Changelog / what's new".

### Changed
- Every release on GitHub now carries its changelog as the release notes.
- **Windows-only.** Rust Browser is now built for Windows 10/11 only. The Linux and macOS code, the Linux build and their docs are gone, which makes the app simpler and lets it rely fully on WebView2.
- Shortcuts use `Ctrl` only. The Windows key no longer acts as `Ctrl`.
- Releases ship as a single `RustBrowser.exe` (WebView2 is linked in), plus a zip and checksums.

## 0.2.0 - 2026-12-17

### New
- **Automatic updates.** Rust Browser checks GitHub for a new release each time it opens and offers **Update to vX** in the toolbar. Downloads are verified with SHA-256 before they're installed; your tabs are kept across the restart.
- **Built-in ad and tracker blocker (Shield)** using EasyList and EasyPrivacy, with a per-site off switch and a blocked counter.
- **Anti-tracking:** Edge tracking prevention, Global Privacy Control, and tracking tags (`utm_`, `fbclid`, `gclid`, ...) stripped from links.
- **Site cache** next to `RustBrowser.exe` with a size you choose (`Ctrl+K` → `cache 4gb`).
- **Hardware acceleration** (GPU rasterization, zero-copy, GPU video decode).
- **Address bar prediction** from your most-visited sites and popular sites.

### Changed
- Faster startup: one shared engine for all tabs, and no white flash.
- Background tabs unload sooner (after 10 idle minutes, or beyond 4 loaded), but never while playing audio.
- Back/Forward restore pages instantly from memory.

### Fixed
- Tabs couldn't be closed: the × button lost clicks, and right-click silently pinned tabs (which hid ×). Pinned tabs now show a × on hover and unpin on double-click.
- Closing the last tab now closes the window.

## 0.1.0 - 2026-12-16

- First version: tabs, address bar, quick switcher (`Ctrl+K`), keyboard shortcuts, session restore, history, automatic unloading of idle tabs, dark/light theme.
