//! The web interface's protocol, without sockets: the request head, the
//! query string, which paths a request may touch, JSON text and the PIN.
//! `webui.rs` serves it; the tests run on the desktop (`platform-tests`).
//!
//! - **Paths** are `ux0:` paths. Anything can be listed and downloaded,
//!   except the SteamGridDB key. Writing, deleting and creating folders is
//!   limited to the user's own folders ([`WRITE_ROOTS`]): `ux0:app`,
//!   `ux0:patch` and the system's folders stay out of reach of a browser.
//! - **The PIN** is four digits the app shows on the console; every request
//!   but the page itself carries it in `x-pin`.

/// Folders of `ux0:` a request may write to, delete from and create in.
pub const WRITE_ROOTS: &[&str] = &["ux0:data", "ux0:pspemu", "ux0:install", "ux0:picture", "ux0:music", "ux0:video", "ux0:iso", "ux0:ISO", "ux0:roms", "ux0:ROMS"];

/// The largest request head read, in bytes.
pub const HEAD_MAX: usize = 8 * 1024;

/// One request's head.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Head {
    pub method: String,
    pub path: String,
    pub query: Vec<(String, String)>,
    pub length: u64,
    pub pin: String,
}

impl Head {
    /// The first value of query key `key`.
    pub fn get(&self, key: &str) -> Option<&str> {
        self.query.iter().find(|(name, _)| name == key).map(|(_, value)| value.as_str())
    }
}

/// Read the head: the request line and the headers, up to the blank line.
pub fn parse_head(bytes: &[u8]) -> Option<Head> {
    let text = std::str::from_utf8(bytes).ok()?;
    let mut lines = text.split("\r\n");
    let mut line = lines.next()?.split(' ');
    let method = line.next()?.to_string();
    let target = line.next()?;
    if !line.next()?.starts_with("HTTP/1.") || !matches!(method.as_str(), "GET" | "PUT" | "POST" | "DELETE" | "HEAD") {
        return None;
    }
    let (path, query) = match target.split_once('?') {
        Some((path, query)) => (path, query),
        None => (target, ""),
    };
    let mut head = Head { method, path: percent_decode(path), query: parse_query(query), ..Default::default() };
    for line in lines {
        let Some((name, value)) = line.split_once(':') else { continue };
        match name.trim().to_ascii_lowercase().as_str() {
            "content-length" => head.length = value.trim().parse().ok()?,
            "x-pin" => head.pin = value.trim().to_string(),
            _ => {}
        }
    }
    Some(head)
}

/// `a=1&b=x%20y` as pairs, decoded.
pub fn parse_query(query: &str) -> Vec<(String, String)> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .map(|pair| {
            let (name, value) = pair.split_once('=').unwrap_or((pair, ""));
            (percent_decode(name), percent_decode(value))
        })
        .collect()
}

/// `%XX` and `+` decoded; a bad escape stays as written.
pub fn percent_decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'%' if bytes.get(at + 1).zip(bytes.get(at + 2)).is_some_and(|(a, b)| a.is_ascii_hexdigit() && b.is_ascii_hexdigit()) => {
                let hex = |b: u8| (b as char).to_digit(16).unwrap_or(0) as u8;
                out.push(hex(bytes[at + 1]) << 4 | hex(bytes[at + 2]));
                at += 3;
            }
            b'+' => {
                out.push(b' ');
                at += 1;
            }
            byte => {
                out.push(byte);
                at += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A path a request names, checked: `ux0:` plus a plain path, with no `..`,
/// no backslash, no control character and no empty part. A trailing `/` is
/// dropped; `ux0:` alone is the root.
pub fn safe_path(raw: &str) -> Option<String> {
    let rest = raw.strip_prefix("ux0:")?;
    if raw.len() > 400 || raw.bytes().any(|b| b < 0x20 || b == b'\\' || b == 0x7f) {
        return None;
    }
    let rest = rest.trim_matches('/');
    if rest.is_empty() {
        return Some(String::from("ux0:"));
    }
    if rest.split('/').any(|part| part.is_empty() || part == "." || part == ".." || part.contains(':')) {
        return None;
    }
    Some(format!("ux0:{rest}"))
}

/// Whether `path` (already [`safe_path`]) is inside a folder a request may
/// change, and is not such a folder itself.
pub fn writable(path: &str) -> bool {
    WRITE_ROOTS.iter().any(|root| path.len() > root.len() && path.starts_with(root) && path.as_bytes()[root.len()] == b'/')
}

/// Whether `path` may be sent to a browser: not the SteamGridDB key.
pub fn readable(path: &str) -> bool {
    !path.rsplit('/').next().unwrap_or("").eq_ignore_ascii_case("steamgriddb.txt")
}

/// `text` as a JSON string with its quotes.
pub fn json_str(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The status line's reason for the codes the server sends.
pub fn reason(code: u16) -> &'static str {
    match code {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        409 => "Conflict",
        413 => "Payload Too Large",
        500 => "Internal Server Error",
        507 => "Insufficient Storage",
        _ => "OK",
    }
}

/// The response head for `code` with a body of `length` bytes of `kind`.
pub fn response_head(code: u16, kind: &str, length: u64, download: Option<&str>) -> String {
    let mut head = format!("HTTP/1.1 {code} {}\r\nContent-Type: {kind}\r\nContent-Length: {length}\r\nCache-Control: no-store\r\nConnection: close\r\n", reason(code));
    if let Some(name) = download {
        let plain: String = name.chars().map(|c| if c.is_ascii_graphic() && !matches!(c, '"' | '\\' | ';') { c } else { '_' }).collect();
        head.push_str(&format!("Content-Disposition: attachment; filename=\"{plain}\"\r\n"));
    }
    head.push_str("\r\n");
    head
}

/// A PIN of four digits from `seed`.
pub fn make_pin(seed: u64) -> String {
    let mixed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1_442_695_040_888_963_407);
    format!("{:04}", (mixed >> 33) % 10_000)
}

/// Whether `given` is `pin`; the comparison does not stop at the first
/// difference.
pub fn pin_ok(pin: &str, given: &str) -> bool {
    let (a, b) = (pin.as_bytes(), given.as_bytes());
    let mut diff = a.len() ^ b.len();
    for i in 0..a.len().max(b.len()) {
        diff |= (a.get(i).copied().unwrap_or(0) ^ b.get(i).copied().unwrap_or(1)) as usize;
    }
    diff == 0
}

/// The name of a file or folder to create: one component.
pub fn plain_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 120 && !name.starts_with('.') && !name.contains(['/', '\\', ':']) && !name.bytes().any(|b| b < 0x20)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_head_is_read_with_its_query_and_headers() {
        let head = parse_head(b"PUT /api/put?path=ux0%3Adata%2Fa%20b.png&x=1 HTTP/1.1\r\nHost: v\r\nContent-Length: 42\r\nX-Pin: 1234\r\n").unwrap();
        assert_eq!(head.method, "PUT");
        assert_eq!(head.path, "/api/put");
        assert_eq!(head.get("path"), Some("ux0:data/a b.png"));
        assert_eq!((head.length, head.pin.as_str()), (42, "1234"));
        assert!(parse_head(b"BREW / HTTP/1.1\r\n").is_none());
        assert!(parse_head(b"GET /\r\n").is_none());
        assert!(parse_head(b"GET / HTTP/1.1\r\nContent-Length: x\r\n").is_none());
    }

    #[test]
    fn percent_decoding_keeps_a_bad_escape() {
        assert_eq!(percent_decode("a%20b+c"), "a b c");
        assert_eq!(percent_decode("100%"), "100%");
        assert_eq!(percent_decode("%zz"), "%zz");
        assert_eq!(percent_decode("%e2%82%ac"), "€");
    }

    #[test]
    fn only_plain_ux0_paths_pass() {
        assert_eq!(safe_path("ux0:").as_deref(), Some("ux0:"));
        assert_eq!(safe_path("ux0:/").as_deref(), Some("ux0:"));
        assert_eq!(safe_path("ux0:data/PocketShelf/").as_deref(), Some("ux0:data/PocketShelf"));
        assert_eq!(safe_path("ux0:/data/a.png").as_deref(), Some("ux0:data/a.png"));
        for bad in ["ur0:data", "data/a", "ux0:data/../app", "ux0:data/./a", "ux0:data//a", "ux0:data\\a", "ux0:data/a:b", "ux0:data/a\u{1}", "ux0:.."] {
            assert_eq!(safe_path(bad), None, "{bad}");
        }
    }

    #[test]
    fn a_browser_writes_only_in_the_users_folders() {
        assert!(writable("ux0:data/PocketShelf/art/a.png"));
        assert!(writable("ux0:pspemu/ISO/a.iso"));
        assert!(!writable("ux0:data"));
        assert!(!writable("ux0:database/a"));
        assert!(!writable("ux0:app/PCSA00069/eboot.bin"));
        assert!(!writable("ux0:patch/PCSA00069"));
        assert!(!writable("ux0:"));
        assert!(!readable("ux0:data/PocketShelf/steamgriddb.txt"));
        assert!(!readable("ux0:data/PocketShelf/SteamGridDB.TXT"));
        assert!(readable("ux0:data/PocketShelf/log.txt"));
    }

    #[test]
    fn json_text_is_escaped() {
        assert_eq!(json_str("a\"b\\c\n\u{1}é"), "\"a\\\"b\\\\c\\n\\u0001é\"");
    }

    #[test]
    fn the_pin_has_four_digits_and_a_wrong_one_fails() {
        for seed in [0, 1, 123_456_789, u64::MAX] {
            let pin = make_pin(seed);
            assert_eq!(pin.len(), 4);
            assert!(pin.bytes().all(|b| b.is_ascii_digit()));
        }
        assert!(pin_ok("0420", "0420"));
        assert!(!pin_ok("0420", "0421"));
        assert!(!pin_ok("0420", "042"));
        assert!(!pin_ok("0420", ""));
        assert!(!pin_ok("0420", "04200"));
    }

    #[test]
    fn a_download_name_is_made_safe() {
        let head = response_head(200, "text/plain", 5, Some("a\"b;é.txt"));
        assert!(head.contains("filename=\"a_b__.txt\""));
        assert!(head.contains("Content-Length: 5\r\n"));
        assert!(head.ends_with("\r\n\r\n"));
        assert!(plain_name("a b.png"));
        assert!(!plain_name("../a") && !plain_name(".hidden") && !plain_name(""));
    }
}
