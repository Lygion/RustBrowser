//! Browser keyboard shortcuts, read from real key presses (Windows virtual
//! key codes). Pages can't fake these: they are handled by the engine before
//! the page sees the key, so a website can't trigger browser commands.

/// The command for a key press, if it is a browser shortcut.
pub fn command(vk: u32, ctrl: bool, alt: bool, shift: bool) -> Option<&'static str> {
    const TAB: u32 = 0x09;
    const PAGE_UP: u32 = 0x21;
    const PAGE_DOWN: u32 = 0x22;
    const HOME: u32 = 0x24;
    const LEFT: u32 = 0x25;
    const RIGHT: u32 = 0x27;
    const ADD: u32 = 0x6B;
    const SUBTRACT: u32 = 0x6D;
    const NUM0: u32 = 0x60;
    const F4: u32 = 0x73;
    const F5: u32 = 0x74;
    const F6: u32 = 0x75;
    const F11: u32 = 0x7A;
    const F12: u32 = 0x7B;
    const PLUS: u32 = 0xBB; // "=" / "+" key
    const COMMA: u32 = 0xBC;
    const MINUS: u32 = 0xBD;
    const LBRACKET: u32 = 0xDB;
    const RBRACKET: u32 = 0xDD;
    let key = |c: u8| vk == c as u32;
    Some(match (ctrl, alt, shift) {
        (false, false, false) => match vk {
            F5 => "reload",
            F6 => "focus_url",
            F11 => "fullscreen",
            F12 => "devtools",
            _ => return None,
        },
        (false, true, false) => match vk {
            LEFT => "back",
            RIGHT => "forward",
            HOME => "home",
            _ if key(b'D') => "focus_url",
            _ => return None,
        },
        (true, false, false) => match vk {
            TAB | PAGE_DOWN => "next_tab",
            PAGE_UP => "prev_tab",
            F4 => "close_tab",
            F5 => "hard_reload",
            PLUS | ADD => "zoom_in",
            MINUS | SUBTRACT => "zoom_out",
            NUM0 => "zoom_reset",
            LBRACKET => "back",
            RBRACKET => "forward",
            COMMA => "options",
            0x30 => "zoom_reset",
            0x31..=0x38 => TAB_N[(vk - 0x31) as usize],
            0x39 => "tab_last",
            _ if key(b'T') => "new_tab",
            _ if key(b'W') => "close_tab",
            _ if key(b'L') => "focus_url",
            _ if key(b'R') => "reload",
            _ if key(b'K') => "palette",
            _ if key(b'H') => "history",
            _ if key(b'D') => "bookmark",
            _ => return None,
        },
        (true, false, true) => match vk {
            TAB => "prev_tab",
            PLUS | ADD => "zoom_in",
            _ if key(b'T') => "reopen_tab",
            _ if key(b'R') => "hard_reload",
            _ if key(b'A') => "palette",
            _ if key(b'I') => "devtools",
            _ if key(b'P') => "pin_tab",
            _ if key(b'U') => "unload_background",
            _ if key(b'D') => "duplicate_tab",
            _ if key(b'O') => "bookmarks",
            _ if key(b'B') => "bookmarks_bar",
            _ => return None,
        },
        _ => return None,
    })
}

const TAB_N: [&str; 8] = ["tab_1", "tab_2", "tab_3", "tab_4", "tab_5", "tab_6", "tab_7", "tab_8"];

/// Commands that make sense to repeat while the key is held down.
pub fn repeats(cmd: &str) -> bool {
    matches!(cmd, "next_tab" | "prev_tab" | "zoom_in" | "zoom_out" | "back" | "forward")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_keys() {
        assert_eq!(command(b'T' as u32, true, false, false), Some("new_tab"));
        assert_eq!(command(b'T' as u32, true, false, true), Some("reopen_tab"));
        assert_eq!(command(0x33, true, false, false), Some("tab_3"));
        assert_eq!(command(0x39, true, false, false), Some("tab_last"));
        assert_eq!(command(0x25, false, true, false), Some("back"));
        assert_eq!(command(0x74, false, false, false), Some("reload"));
        assert_eq!(command(b'T' as u32, false, false, false), None, "plain typing is not a shortcut");
        assert_eq!(command(b'C' as u32, true, false, false), None, "copy stays with the page");
        assert!(repeats("zoom_in") && !repeats("new_tab"));
    }
}
