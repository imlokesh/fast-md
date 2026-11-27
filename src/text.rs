//! Reading and writing documents without changing their encoding or line endings.

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Encoding {
    #[default]
    Utf8,
    Utf8Bom,
    Utf16Le,
    Utf16Be,
    /// Not valid UTF-8 / UTF-16: shown lossily, never saved.
    Unknown,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Eol {
    #[default]
    Lf,
    Crlf,
    Cr,
}

#[derive(Clone, Copy, Debug, Default)]
pub struct Format {
    pub encoding: Encoding,
    pub eol: Eol,
}

/// Normalizes line endings to `\n` (the editor's internal form). Returns the text and the file's
/// line-ending style; files with mixed endings get the most common one.
fn normalize(s: String) -> (String, Eol) {
    if !s.contains('\r') {
        return (s, Eol::Lf);
    }
    let b = s.as_bytes();
    let (mut lf, mut crlf, mut cr) = (0usize, 0usize, 0usize);
    let mut i = 0;
    while i < b.len() {
        match b[i] {
            b'\r' if b.get(i + 1) == Some(&b'\n') => {
                crlf += 1;
                i += 1;
            }
            b'\r' => cr += 1,
            b'\n' => lf += 1,
            _ => {}
        }
        i += 1;
    }
    let eol = if crlf >= lf && crlf >= cr {
        Eol::Crlf
    } else if cr > lf {
        Eol::Cr
    } else {
        Eol::Lf
    };
    (s.replace("\r\n", "\n").replace('\r', "\n"), eol)
}

/// Replaces `path` with `bytes` via a temporary file + rename, so a failed write never leaves a
/// truncated document behind.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    let name = path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let tmp = path.with_file_name(format!(".{name}.fast-md-tmp"));
    let result = (|| {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
        drop(f);
        std::fs::rename(&tmp, path) // MoveFileExW(REPLACE_EXISTING) on Windows
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
        // e.g. no permission to create files in the folder, but the file itself is writable
        if path.exists() {
            return std::fs::write(path, bytes);
        }
    }
    result
}

fn decode_utf16(bytes: &[u8], le: bool) -> Option<String> {
    if bytes.len() % 2 != 0 {
        return None;
    }
    let units = bytes.chunks_exact(2).map(|c| {
        if le { u16::from_le_bytes([c[0], c[1]]) } else { u16::from_be_bytes([c[0], c[1]]) }
    });
    char::decode_utf16(units).collect::<Result<String, _>>().ok()
}

pub fn decode(bytes: Vec<u8>) -> (String, Format) {
    let (text, encoding) = if let Some(rest) = bytes.strip_prefix(b"\xEF\xBB\xBF") {
        match std::str::from_utf8(rest) {
            Ok(s) => (s.to_owned(), Encoding::Utf8Bom),
            Err(_) => (String::from_utf8_lossy(rest).into_owned(), Encoding::Unknown),
        }
    } else if let Some(rest) = bytes.strip_prefix(b"\xFF\xFE") {
        match decode_utf16(rest, true) {
            Some(s) => (s, Encoding::Utf16Le),
            None => (String::from_utf8_lossy(&bytes).into_owned(), Encoding::Unknown),
        }
    } else if let Some(rest) = bytes.strip_prefix(b"\xFE\xFF") {
        match decode_utf16(rest, false) {
            Some(s) => (s, Encoding::Utf16Be),
            None => (String::from_utf8_lossy(&bytes).into_owned(), Encoding::Unknown),
        }
    } else {
        match String::from_utf8(bytes) {
            Ok(s) => (s, Encoding::Utf8),
            Err(e) => (String::from_utf8_lossy(e.as_bytes()).into_owned(), Encoding::Unknown),
        }
    };
    let (text, eol) = normalize(text);
    (text, Format { encoding, eol })
}

/// Encodes `md` (with `\n` line endings) back into the file's original format.
/// Returns `None` for files whose encoding we can't round-trip.
pub fn encode(md: &str, fmt: Format) -> Option<Vec<u8>> {
    let owned;
    let text = match fmt.eol {
        Eol::Lf => md,
        Eol::Crlf => {
            owned = md.replace('\n', "\r\n");
            owned.as_str()
        }
        Eol::Cr => {
            owned = md.replace('\n', "\r");
            owned.as_str()
        }
    };
    Some(match fmt.encoding {
        Encoding::Utf8 => text.as_bytes().to_vec(),
        Encoding::Utf8Bom => [b"\xEF\xBB\xBF".as_slice(), text.as_bytes()].concat(),
        Encoding::Utf16Le => {
            let mut v = vec![0xFF, 0xFE];
            text.encode_utf16().for_each(|u| v.extend_from_slice(&u.to_le_bytes()));
            v
        }
        Encoding::Utf16Be => {
            let mut v = vec![0xFE, 0xFF];
            text.encode_utf16().for_each(|u| v.extend_from_slice(&u.to_be_bytes()));
            v
        }
        Encoding::Unknown => return None,
    })
}

/// Reads a document. A missing file is treated as a new, empty document.
pub fn read(path: &Path) -> std::io::Result<(String, Format)> {
    match std::fs::read(path) {
        Ok(bytes) => Ok(decode(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Default::default()),
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn roundtrip(bytes: &[u8]) {
        let (s, f) = decode(bytes.to_vec());
        assert_eq!(encode(&s, f).unwrap(), bytes);
    }

    #[test]
    fn roundtrips() {
        roundtrip(b"# hi\nthere\n");
        roundtrip(b"# hi\r\nthere\r\n");
        roundtrip(b"old\rmac\r");
        roundtrip(b"\xEF\xBB\xBF# caf\xC3\xA9\r\n");
        let le: Vec<u8> = [0xFF, 0xFE].into_iter().chain("a\r\nb".encode_utf16().flat_map(u16::to_le_bytes)).collect();
        roundtrip(&le);
        let be: Vec<u8> = [0xFE, 0xFF].into_iter().chain("x\ny".encode_utf16().flat_map(u16::to_be_bytes)).collect();
        roundtrip(&be);
    }

    #[test]
    fn normalizes_for_editor() {
        let (s, f) = decode(b"a\r\nb\r\n".to_vec());
        assert_eq!(s, "a\nb\n");
        assert_eq!(f.eol, Eol::Crlf);
        assert_eq!(encode("a\nb\nc", f).unwrap(), b"a\r\nb\r\nc");
    }

    #[test]
    fn mixed_uses_majority() {
        let (_, f) = decode(b"a\r\nb\r\nc\nd".to_vec());
        assert_eq!(f.eol, Eol::Crlf);
        let (_, f) = decode(b"a\nb\nc\r\n".to_vec());
        assert_eq!(f.eol, Eol::Lf);
    }

    #[test]
    fn atomic_write_replaces() {
        let dir = std::env::temp_dir().join(format!("fast-md-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let p = dir.join("a.md");
        std::fs::write(&p, b"old contents").unwrap();
        write_atomic(&p, b"new").unwrap();
        assert_eq!(std::fs::read(&p).unwrap(), b"new");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn unknown_is_not_saveable() {
        let (_, f) = decode(b"caf\xE9".to_vec());
        assert_eq!(f.encoding, Encoding::Unknown);
        assert!(encode("x", f).is_none());
    }
}
