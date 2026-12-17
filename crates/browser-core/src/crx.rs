//! Chrome extension packages (CRX2 / CRX3): a small header, then a zip.

/// The zip inside a `.crx` file, or `None` if it isn't one.
pub fn zip_payload(crx: &[u8]) -> Option<&[u8]> {
    if crx.len() < 12 || &crx[..4] != b"Cr24" {
        return None;
    }
    let u32_at = |i: usize| -> Option<usize> {
        Some(u32::from_le_bytes(crx.get(i..i + 4)?.try_into().ok()?) as usize)
    };
    let start = match u32_at(4)? {
        // Version 3: header length, then the header.
        3 => 12usize.checked_add(u32_at(8)?)?,
        // Version 2: public key and signature lengths.
        2 => 16usize.checked_add(u32_at(8)?)?.checked_add(u32_at(12)?)?,
        _ => return None,
    };
    let zip = crx.get(start..)?;
    zip.starts_with(b"PK\x03\x04").then_some(zip)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn crx3_and_crx2() {
        let mut v3 = b"Cr24".to_vec();
        v3.extend(3u32.to_le_bytes());
        v3.extend(5u32.to_le_bytes());
        v3.extend(b"hdr!!PK\x03\x04rest");
        assert_eq!(zip_payload(&v3), Some(&b"PK\x03\x04rest"[..]));

        let mut v2 = b"Cr24".to_vec();
        v2.extend(2u32.to_le_bytes());
        v2.extend(2u32.to_le_bytes());
        v2.extend(3u32.to_le_bytes());
        v2.extend(b"kksssPK\x03\x04z");
        assert_eq!(zip_payload(&v2), Some(&b"PK\x03\x04z"[..]));

        assert_eq!(zip_payload(b"PK\x03\x04"), None);
        let mut bad = b"Cr24".to_vec();
        bad.extend(3u32.to_le_bytes());
        bad.extend(999u32.to_le_bytes());
        assert_eq!(zip_payload(&bad), None);
    }
}
