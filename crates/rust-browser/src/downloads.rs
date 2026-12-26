//! Downloads: ask where to save (Windows' Save As dialog), track progress,
//! and let the toolbar's downloads menu open, show or cancel them.
//!
//! WebView2 reports a download on the engine's own thread. The Save As
//! dialog must not run inside that callback, so the download is held (a
//! deferral) and the main loop shows the dialog, then lets it continue.

use std::cell::RefCell;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use webview2_com::Microsoft::Web::WebView2::Win32::*;

#[derive(Debug, Clone)]
pub enum DlEv {
    /// Ask where to save download `key` (suggested path).
    Ask { key: u64, url: String, suggested: PathBuf },
    /// A download started (after the location was chosen).
    Started { key: u64, url: String, path: PathBuf, total: u64 },
    Progress { key: u64, received: u64, total: u64 },
    /// Finished: completed (true) or failed / cancelled (false).
    Done { key: u64, ok: bool, path: Option<PathBuf> },
}

type Pending = (ICoreWebView2DownloadStartingEventArgs, ICoreWebView2Deferral, String);

thread_local! {
    static PENDING: RefCell<HashMap<u64, Pending>> = RefCell::new(HashMap::new());
    static OPS: RefCell<HashMap<u64, ICoreWebView2DownloadOperation>> = RefCell::new(HashMap::new());
    static NEXT: std::cell::Cell<u64> = const { std::cell::Cell::new(1) };
    /// Recent downloads (when, url, file name without " (1)"), to drop repeats.
    static RECENT: RefCell<Vec<(std::time::Instant, String, String)>> = const { RefCell::new(Vec::new()) };
}

/// `cat (2).gif` -> `cat.gif`: the engine numbers a name that's taken.
fn base_name(p: &Path) -> String {
    let name = p.file_name().and_then(|n| n.to_str()).unwrap_or("").to_lowercase();
    let (stem, ext) = match name.rfind('.') {
        Some(i) if i > 0 => (&name[..i], &name[i..]),
        _ => (name.as_str(), ""),
    };
    let stem = match stem.rfind(" (") {
        Some(i) if stem.ends_with(')') && stem[i + 2..stem.len() - 1].chars().all(|c| c.is_ascii_digit()) => &stem[..i],
        _ => stem,
    };
    format!("{stem}{ext}")
}

/// Some pages start the same download twice in a row (a click handler
/// plus the link itself, or a script retrying). The second one would ask
/// again and save a copy, so it is dropped.
fn is_repeat(url: &str, name: &str) -> bool {
    let now = std::time::Instant::now();
    RECENT.with(|r| {
        let mut r = r.borrow_mut();
        r.retain(|(t, _, _)| now.duration_since(*t).as_secs() < 10);
        let dup = r.iter().any(|(_, u, n)| u == url || (!name.is_empty() && n == name));
        if !dup {
            r.push((now, url.to_string(), name.to_string()));
        }
        dup
    })
}

/// How downloads should be saved (read on every download).
pub struct Policy {
    pub ask: bool,
    /// Folder to save in when not asking ("" = Windows' Downloads folder).
    pub folder: String,
}

/// Watch a tab's downloads. `policy` is read when a download starts.
pub fn hook(
    wv: &wry::WebView,
    policy: impl Fn() -> Policy + 'static,
    send: impl Fn(DlEv) + Clone + 'static,
) {
    use webview2_com::{DownloadStartingEventHandler, take_pwstr};
    use windows::core::{HSTRING, Interface, PWSTR};
    use wry::WebViewExtWindows;
    let Ok(core4) = wv.webview().cast::<ICoreWebView2_4>() else { return };
    let mut token = Default::default();
    let _ = unsafe {
        core4.add_DownloadStarting(
            &DownloadStartingEventHandler::create(Box::new(move |_, args| {
                let Some(args) = args else { return Ok(()) };
                let op = args.DownloadOperation()?;
                let mut p = PWSTR::null();
                op.Uri(&mut p)?;
                let url = take_pwstr(p);
                let mut p = PWSTR::null();
                args.ResultFilePath(&mut p)?;
                let suggested = PathBuf::from(take_pwstr(p));
                // Our own downloads UI replaces the engine's.
                args.SetHandled(true)?;
                if is_repeat(&url, &base_name(&suggested)) {
                    args.SetCancel(true)?;
                    return Ok(());
                }
                let key = NEXT.with(|n| {
                    let k = n.get();
                    n.set(k + 1);
                    k
                });
                track(key, &op, send.clone());
                let pol = policy();
                if pol.ask {
                    let deferral = args.GetDeferral()?;
                    PENDING.with(|m| m.borrow_mut().insert(key, (args.clone(), deferral, url.clone())));
                    send(DlEv::Ask { key, url, suggested });
                } else {
                    let path = match folder(&pol.folder) {
                        Some(dir) => unique(&dir.join(suggested.file_name().unwrap_or_default())),
                        None => suggested,
                    };
                    args.SetResultFilePath(&HSTRING::from(path.as_path()))?;
                    let total = total_bytes(&op);
                    send(DlEv::Started { key, url, path, total });
                }
                Ok(())
            })),
            &mut token,
        )
    };
}

fn total_bytes(op: &ICoreWebView2DownloadOperation) -> u64 {
    let mut t = 0i64;
    unsafe {
        let _ = op.TotalBytesToReceive(&mut t);
    }
    t.max(0) as u64
}

fn track(key: u64, op: &ICoreWebView2DownloadOperation, send: impl Fn(DlEv) + Clone + 'static) {
    use webview2_com::{BytesReceivedChangedEventHandler, StateChangedEventHandler, take_pwstr};
    use windows::core::PWSTR;
    OPS.with(|m| m.borrow_mut().insert(key, op.clone()));
    let last = std::rc::Rc::new(std::cell::Cell::new((0u64, std::time::Instant::now())));
    let s1 = send.clone();
    let (mut t1, mut t2) = (Default::default(), Default::default());
    unsafe {
        let _ = op.add_BytesReceivedChanged(
            &BytesReceivedChangedEventHandler::create(Box::new(move |op, _| {
                let Some(op) = op else { return Ok(()) };
                let mut r = 0i64;
                op.BytesReceived(&mut r)?;
                let total = total_bytes(&op);
                // At most a few updates a second.
                let (_, at) = last.get();
                if at.elapsed().as_millis() >= 250 {
                    last.set((r as u64, std::time::Instant::now()));
                    s1(DlEv::Progress { key, received: r.max(0) as u64, total });
                }
                Ok(())
            })),
            &mut t1,
        );
        let _ = op.add_StateChanged(
            &StateChangedEventHandler::create(Box::new(move |op, _| {
                let Some(op) = op else { return Ok(()) };
                let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
                op.State(&mut st)?;
                if st == COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS {
                    return Ok(());
                }
                let ok = st == COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED;
                let mut p = PWSTR::null();
                let path = op.ResultFilePath(&mut p).ok().map(|_| PathBuf::from(take_pwstr(p)));
                OPS.with(|m| m.borrow_mut().remove(&key));
                send(DlEv::Done { key, ok, path });
                Ok(())
            })),
            &mut t2,
        );
    }
}

/// Finish asking: save to `path`, or cancel the download (None).
/// Returns the url and the download's total size if it goes ahead.
pub fn resolve(key: u64, path: Option<&Path>) -> Option<(String, u64)> {
    use windows::core::HSTRING;
    let (args, deferral, url) = PENDING.with(|m| m.borrow_mut().remove(&key))?;
    // The repeat window starts again once you've answered the dialog.
    RECENT.with(|r| {
        for e in r.borrow_mut().iter_mut().filter(|e| e.1 == url) {
            e.0 = std::time::Instant::now();
        }
    });
    let out = unsafe {
        match path {
            Some(p) => {
                let _ = args.SetResultFilePath(&HSTRING::from(p));
                let total = args.DownloadOperation().map(|op| total_bytes(&op)).unwrap_or(0);
                Some((url, total))
            }
            None => {
                let _ = args.SetCancel(true);
                OPS.with(|m| m.borrow_mut().remove(&key));
                None
            }
        }
    };
    unsafe {
        let _ = deferral.Complete();
    }
    out
}

/// Ask a download where it stands: (received, total, state), state being
/// "progress", "done" or "failed". None when the engine can't say (the tab
/// it started in was closed, which stops its updates).
pub fn poll(key: u64) -> Option<(u64, u64, &'static str)> {
    let op = OPS.with(|m| m.borrow().get(&key).cloned())?;
    unsafe {
        let mut st = COREWEBVIEW2_DOWNLOAD_STATE::default();
        op.State(&mut st).ok()?;
        let mut r = 0i64;
        op.BytesReceived(&mut r).ok()?;
        let state = match st {
            COREWEBVIEW2_DOWNLOAD_STATE_IN_PROGRESS => "progress",
            COREWEBVIEW2_DOWNLOAD_STATE_COMPLETED => "done",
            _ => "failed",
        };
        if state != "progress" {
            OPS.with(|m| m.borrow_mut().remove(&key));
        }
        Some((r.max(0) as u64, total_bytes(&op), state))
    }
}

pub fn cancel(key: u64) {
    if let Some(op) = OPS.with(|m| m.borrow().get(&key).cloned()) {
        unsafe {
            let _ = op.Cancel();
        }
    }
}

/// The download folder: the configured one, else Windows' Downloads.
pub fn folder(configured: &str) -> Option<PathBuf> {
    let c = configured.trim();
    if !c.is_empty() {
        let p = PathBuf::from(c);
        if std::fs::create_dir_all(&p).is_ok() {
            return Some(p);
        }
    }
    None
}

pub fn default_folder() -> PathBuf {
    std::env::var_os("USERPROFILE")
        .map(|h| PathBuf::from(h).join("Downloads"))
        .unwrap_or_else(std::env::temp_dir)
}

/// `name.ext`, else `name (1).ext`, `name (2).ext`...
fn unique(p: &Path) -> PathBuf {
    if !p.exists() {
        return p.to_path_buf();
    }
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("download");
    let ext = p.extension().and_then(|s| s.to_str()).map(|e| format!(".{e}")).unwrap_or_default();
    let dir = p.parent().unwrap_or(Path::new("."));
    (1..1000)
        .map(|i| dir.join(format!("{stem} ({i}){ext}")))
        .find(|c| !c.exists())
        .unwrap_or_else(|| p.to_path_buf())
}

/// Windows' Save As dialog. Starts in `dir` (if given) with the suggested
/// file name. None if the user cancels.
pub fn save_dialog(owner: isize, suggested: &Path, dir: Option<&Path>) -> Option<PathBuf> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Controls::Dialogs::*;
    use windows::core::{PCWSTR, PWSTR};
    let name = suggested.file_name()?.to_string_lossy().to_string();
    let start = dir
        .map(Path::to_path_buf)
        .or_else(|| suggested.parent().map(Path::to_path_buf))
        .unwrap_or_else(default_folder);
    let mut buf: Vec<u16> = name.encode_utf16().collect();
    buf.resize(32_768, 0);
    let dir_w: Vec<u16> = start.as_os_str().to_string_lossy().encode_utf16().chain([0]).collect();
    let ext = suggested.extension().map(|e| e.to_string_lossy().to_string()).unwrap_or_default();
    let ext_w: Vec<u16> = ext.encode_utf16().chain([0]).collect();
    let filter: Vec<u16> = if ext.is_empty() {
        "All files\0*.*\0\0".encode_utf16().collect()
    } else {
        format!("{} file (*.{ext})\0*.{ext}\0All files\0*.*\0\0", ext.to_uppercase()).encode_utf16().collect()
    };
    let title: Vec<u16> = "Save download".encode_utf16().chain([0]).collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND(owner as *mut _),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrInitialDir: PCWSTR(dir_w.as_ptr()),
        lpstrTitle: PCWSTR(title.as_ptr()),
        lpstrDefExt: if ext.is_empty() { PCWSTR::null() } else { PCWSTR(ext_w.as_ptr()) },
        Flags: OFN_EXPLORER | OFN_OVERWRITEPROMPT | OFN_NOCHANGEDIR | OFN_PATHMUSTEXIST,
        ..Default::default()
    };
    let ok = unsafe { GetSaveFileNameW(&mut ofn) }.as_bool();
    if !ok {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}

/// Open a downloaded file with its app, or show it in Explorer.
pub fn open(path: &Path, show_in_folder: bool) {
    use std::os::windows::process::CommandExt;
    let mut cmd = std::process::Command::new("explorer.exe");
    if show_in_folder {
        cmd.raw_arg(format!("/select,\"{}\"", path.display()));
    } else {
        cmd.arg(path);
    }
    let _ = cmd.spawn();
}

/// Windows' folder picker, starting in `start`. None if cancelled.
pub fn pick_folder(owner: isize, title: &str, start: Option<&Path>) -> Option<PathBuf> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, CoCreateInstance, CoTaskMemFree};
    use windows::Win32::UI::Shell::*;
    use windows_core::HSTRING;
    unsafe {
        let dlg: IFileOpenDialog = CoCreateInstance(&FileOpenDialog, None, CLSCTX_INPROC_SERVER).ok()?;
        let opts = dlg.GetOptions().ok()?;
        dlg.SetOptions(opts | FOS_PICKFOLDERS | FOS_FORCEFILESYSTEM | FOS_PATHMUSTEXIST).ok()?;
        let _ = dlg.SetTitle(&HSTRING::from(title));
        if let Some(dir) = start.filter(|d| d.is_dir())
            && let Ok(item) = SHCreateItemFromParsingName::<_, _, IShellItem>(&HSTRING::from(dir.as_os_str()), None)
        {
            let _ = dlg.SetFolder(&item);
        }
        dlg.Show(Some(HWND(owner as *mut _))).ok()?;
        let item = dlg.GetResult().ok()?;
        let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
        let path = p.to_string().ok();
        CoTaskMemFree(Some(p.0 as *const _));
        path.map(PathBuf::from)
    }
}

/// Windows' Open window for one file of the given type. None if cancelled.
pub fn open_dialog(owner: isize, title: &str, filter: &str) -> Option<PathBuf> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::UI::Controls::Dialogs::*;
    use windows::core::{PCWSTR, PWSTR};
    let mut buf = vec![0u16; 32_768];
    let filter: Vec<u16> = filter.encode_utf16().chain([0, 0]).collect();
    let title: Vec<u16> = title.encode_utf16().chain([0]).collect();
    let mut ofn = OPENFILENAMEW {
        lStructSize: std::mem::size_of::<OPENFILENAMEW>() as u32,
        hwndOwner: HWND(owner as *mut _),
        lpstrFilter: PCWSTR(filter.as_ptr()),
        nFilterIndex: 1,
        lpstrFile: PWSTR(buf.as_mut_ptr()),
        nMaxFile: buf.len() as u32,
        lpstrTitle: PCWSTR(title.as_ptr()),
        Flags: OFN_EXPLORER | OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_NOCHANGEDIR,
        ..Default::default()
    };
    if !unsafe { GetOpenFileNameW(&mut ofn) }.as_bool() {
        return None;
    }
    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(PathBuf::from(String::from_utf16_lossy(&buf[..len])))
}
