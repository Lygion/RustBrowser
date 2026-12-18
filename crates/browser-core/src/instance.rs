//! One browser window at a time. When Rust Browser is already running and is
//! started again (a link clicked in another app, the taskbar icon), the new
//! process hands its addresses to the running one and exits.
//!
//! The running browser listens on a random local port. The port and a random
//! key are written to `instance.json` in the data folder, so only someone who
//! can read your own files can talk to it.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
use std::time::Duration;

#[derive(serde::Serialize, serde::Deserialize)]
struct Info {
    port: u16,
    key: String,
}

fn random_key() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut out = String::new();
    for i in 0..4u64 {
        let mut h = std::collections::hash_map::RandomState::new().build_hasher();
        h.write_u64(i ^ std::process::id() as u64);
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
        out.push_str(&format!("{:016x}", h.finish()));
    }
    out
}

/// Hand `urls` to a running browser. True if one took them (this process
/// should then exit).
pub fn forward(dir: &Path, urls: &[String]) -> bool {
    let Some(info) = std::fs::read(dir.join("instance.json"))
        .ok()
        .and_then(|b| serde_json::from_slice::<Info>(&b).ok())
    else {
        return false;
    };
    let addr = SocketAddr::from(([127, 0, 0, 1], info.port));
    let Ok(mut s) = TcpStream::connect_timeout(&addr, Duration::from_millis(400)) else { return false };
    let _ = s.set_read_timeout(Some(Duration::from_secs(3)));
    let msg = format!("{}\n{}\n", info.key, serde_json::to_string(urls).unwrap_or_default());
    if s.write_all(msg.as_bytes()).is_err() {
        return false;
    }
    let mut reply = String::new();
    let _ = s.read_to_string(&mut reply);
    reply.trim() == "ok"
}

/// Become the running browser: accept addresses from later starts.
/// `on_urls` runs on a background thread.
pub fn listen(dir: &Path, on_urls: impl Fn(Vec<String>) + Send + 'static) -> std::io::Result<()> {
    let l = TcpListener::bind(("127.0.0.1", 0))?;
    let info = Info { port: l.local_addr()?.port(), key: random_key() };
    crate::write_atomic(&dir.join("instance.json"), &serde_json::to_vec(&info)?)?;
    let key = info.key;
    std::thread::spawn(move || {
        for s in l.incoming().flatten() {
            let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
            let mut r = BufReader::new(s.take(256 * 1024));
            let (mut k, mut body) = (String::new(), String::new());
            if r.read_line(&mut k).is_err() || k.trim() != key || r.read_line(&mut body).is_err() {
                continue;
            }
            let urls: Vec<String> = serde_json::from_str(body.trim()).unwrap_or_default();
            on_urls(urls.into_iter().take(50).collect());
            let _ = r.into_inner().into_inner().write_all(b"ok");
        }
    });
    Ok(())
}

/// A command-line argument as an address: Windows file paths (from opening
/// an .html file) become file:/// URLs; anything else is left as typed.
pub fn arg_to_input(arg: &str) -> String {
    let a = arg.trim().trim_matches('"');
    let b = a.as_bytes();
    let drive = b.len() > 2 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/');
    let unc = a.starts_with("\\\\");
    if !(drive || unc) {
        return a.to_string();
    }
    let path = a.replace('\\', "/");
    let mut out = String::from(if unc { "file:" } else { "file:///" });
    for c in path.chars() {
        match c {
            ' ' => out.push_str("%20"),
            '#' => out.push_str("%23"),
            '%' => out.push_str("%25"),
            '?' => out.push_str("%3F"),
            c => out.push(c),
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_become_file_urls() {
        assert_eq!(arg_to_input(r"C:\Users\me\My Page.html"), "file:///C:/Users/me/My%20Page.html");
        assert_eq!(arg_to_input(r"\\server\share\a.htm"), "file://server/share/a.htm");
        assert_eq!(arg_to_input("https://example.com/"), "https://example.com/");
        assert_eq!(arg_to_input("example.com"), "example.com");
    }

    #[test]
    fn second_start_hands_over_urls() {
        let dir = std::env::temp_dir().join(format!("rb-inst-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!forward(&dir, &[]), "nothing running yet");
        let (tx, rx) = std::sync::mpsc::channel();
        listen(&dir, move |u| tx.send(u).unwrap()).unwrap();
        assert!(forward(&dir, &["https://a.com/".into()]));
        assert_eq!(rx.recv_timeout(Duration::from_secs(3)).unwrap(), vec!["https://a.com/".to_string()]);
        // A wrong key is ignored.
        let mut info: Info = serde_json::from_slice(&std::fs::read(dir.join("instance.json")).unwrap()).unwrap();
        info.key = "nope".into();
        std::fs::write(dir.join("instance.json"), serde_json::to_vec(&info).unwrap()).unwrap();
        assert!(!forward(&dir, &["https://b.com/".into()]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
