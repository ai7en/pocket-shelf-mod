//! The web interface: a small HTTP server on the console's Wi-Fi, for
//! managing the app from a browser on the same network (SELECT ▸ System ▸
//! Web interface). It runs while the app runs; the process ends the server
//! with it. The protocol parts are in `webproto.rs`, the page in `web.html`.
//!
//! - **One connection at a time** on one thread. Compress, decompress and
//!   install run as a job on a thread of their own, one at a time with the
//!   game jobs (`gamework::begin`), so the page can poll `/api/job` while a
//!   disc image is written.
//! - **Every request but the page carries the PIN** the screen shows.
//!   There is no TLS: use it on a network you trust.
//! - **Writes** stay in the user's folders (`webproto::WRITE_ROOTS`); an
//!   upload goes to `<name>.part` and takes its name when it is whole.
//! - **Pictures** for a title are PNG files in the data folder; the app is
//!   told by [`Event::WebImage`] and the title takes the file as it does
//!   from Browse. The page converts any image to PNG before it sends it.

use std::fs;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Mutex;
use std::time::Duration;

use shelf_core::host::Event;

use super::webproto::{self as proto, Head};
use crate::host::{log_line, now_us, DATA};

const PORT: u16 = 8080;
const PAGE: &str = include_str!("web.html");
/// A picture sent for a title, at most.
const IMAGE_MAX: u64 = 6 * 1024 * 1024;
/// Entries of a folder listed, at most.
const LIST_MAX: usize = 4000;
/// Apps listed, at most.
const APPS_MAX: usize = 3000;
/// Room left on the card after an upload.
const SPACE_KEEP: u64 = 32 * 1024 * 1024;
const CHUNK: usize = 64 * 1024;
const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0d, 0x0a, 0x1a, 0x0a];

static RUNNING: AtomicBool = AtomicBool::new(false);
/// The server thread is in its loop (it holds the port).
static ALIVE: AtomicBool = AtomicBool::new(false);
static INFO: Mutex<Option<(String, String)>> = Mutex::new(None);
static JOB: Mutex<Job> = Mutex::new(Job { name: String::new(), state: JobState::Idle });

struct Job {
    name: String,
    state: JobState,
}

enum JobState {
    Idle,
    Running,
    Done(Result<String, String>),
}

/// The console's address, when it is on a network.
fn ip_address() -> Option<String> {
    use vitasdk_sys::*;
    if !super::net::ensure_stack() {
        return None;
    }
    unsafe {
        let mut state = 0;
        if sceNetCtlInetGetState(&mut state) < 0 || state != SCE_NETCTL_STATE_CONNECTED as i32 {
            return None;
        }
        let mut info: SceNetCtlInfo = core::mem::zeroed();
        if sceNetCtlInetGetInfo(SCE_NETCTL_INFO_GET_IP_ADDRESS as i32, &mut info) < 0 {
            return None;
        }
        let raw = &info.ip_address;
        let bytes: Vec<u8> = raw.iter().take_while(|c| **c != 0).map(|c| *c as u8).collect();
        String::from_utf8(bytes).ok().filter(|ip| !ip.is_empty())
    }
}

/// Start the server; the address and PIN to show, `None` without Wi-Fi or
/// when the port is taken.
pub fn start(sender: Sender<Event>) -> Option<String> {
    if let Some((address, pin)) = INFO.lock().ok()?.clone() {
        if RUNNING.load(Ordering::Acquire) {
            return Some(format!("{address} PIN {pin}"));
        }
    }
    let ip = ip_address()?;
    // The last thread may still be on its way out of its loop.
    for _ in 0..50 {
        if !ALIVE.load(Ordering::Acquire) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let listener = match TcpListener::bind(("0.0.0.0", PORT)) {
        Ok(listener) => listener,
        Err(error) => {
            log_line(&format!("web: bind {PORT}: {error}"));
            return None;
        }
    };
    // Without non-blocking accept the loop waits in accept(), which still
    // serves requests; it only cannot notice a stop.
    match listener.set_nonblocking(true) {
        Ok(()) => {}
        Err(error) => log_line(&format!("web: set_nonblocking: {error}")),
    }
    log_line(&format!("web: bound {:?}", listener.local_addr()));
    let pin = proto::make_pin(now_us());
    let address = format!("{ip}:{PORT}");
    *INFO.lock().ok()? = Some((address.clone(), pin.clone()));
    RUNNING.store(true, Ordering::Release);
    ALIVE.store(true, Ordering::Release);
    let shown = format!("{address} PIN {pin}");
    let spawned = std::thread::Builder::new().name("shelf-web".into()).stack_size(256 * 1024).spawn(move || serve(listener, pin, sender));
    if spawned.is_err() {
        RUNNING.store(false, Ordering::Release);
        ALIVE.store(false, Ordering::Release);
        return None;
    }
    log_line(&format!("web: listening on {address}"));
    Some(shown)
}

/// Stop the server; a request in progress is dropped.
pub fn stop() {
    if RUNNING.swap(false, Ordering::AcqRel) {
        log_line("web: stopped");
    }
}

fn serve(listener: TcpListener, pin: String, sender: Sender<Event>) {
    while RUNNING.load(Ordering::Acquire) {
        match listener.accept() {
            Ok((stream, from)) => {
                log_line(&format!("web: connection from {from}"));
                let _ = stream.set_nonblocking(false);
                let _ = stream.set_read_timeout(Some(Duration::from_secs(20)));
                let _ = stream.set_write_timeout(Some(Duration::from_secs(20)));
                handle(stream, &pin, &sender);
            }
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(20)),
            Err(error) => {
                log_line(&format!("web: accept: {error}"));
                std::thread::sleep(Duration::from_millis(500));
            }
        }
    }
    drop(listener);
    ALIVE.store(false, Ordering::Release);
}

/// A reply: status, content type and body.
type Reply = (u16, &'static str, Vec<u8>);

fn json(body: String) -> Reply {
    (200, "application/json; charset=utf-8", body.into_bytes())
}

fn fail(code: u16, why: &str) -> Reply {
    (code, "application/json; charset=utf-8", format!("{{\"error\":{}}}", proto::json_str(why)).into_bytes())
}

fn ok() -> Reply {
    json(String::from("{\"ok\":true}"))
}

/// Read the head, answer the request.
fn handle(mut stream: TcpStream, pin: &str, sender: &Sender<Event>) {
    let mut buffer: Vec<u8> = Vec::with_capacity(1024);
    let mut chunk = [0u8; 1024];
    let end = loop {
        if let Some(at) = buffer.windows(4).position(|w| w == b"\r\n\r\n") {
            break at;
        }
        if buffer.len() > proto::HEAD_MAX {
            return;
        }
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => return,
            Ok(n) => buffer.extend_from_slice(&chunk[..n]),
        }
    };
    let Some(head) = proto::parse_head(&buffer[..end + 2]) else {
        log_line("web: bad request head");
        let _ = send(&mut stream, fail(400, "bad request"));
        return;
    };
    let leftover = buffer[end + 4..].to_vec();
    if head.path != "/api/job" {
        log_line(&format!("web: {} {}", head.method, head.path));
    }
    if head.method == "GET" && head.path == "/" {
        let _ = send(&mut stream, (200, "text/html; charset=utf-8", PAGE.as_bytes().to_vec()));
        return;
    }
    if !head.path.starts_with("/api/") {
        let _ = send(&mut stream, fail(404, "not found"));
        return;
    }
    if head.path == "/api/hello" {
        let _ = send(&mut stream, json(format!("{{\"app\":\"Retro Shelf\",\"version\":{}}}", proto::json_str(env!("CARGO_PKG_VERSION")))));
        return;
    }
    if !proto::pin_ok(pin, &head.pin) {
        // A wrong guess costs time.
        std::thread::sleep(Duration::from_millis(700));
        let _ = send(&mut stream, fail(401, "PIN"));
        return;
    }
    // Downloads and uploads move a file through the stream themselves.
    match (head.method.as_str(), head.path.as_str()) {
        ("GET", "/api/get") => {
            download(&mut stream, &head);
            return;
        }
        ("PUT", "/api/put") => {
            let reply = upload(&mut stream, &head, leftover, sender);
            let _ = send(&mut stream, reply);
            return;
        }
        ("PUT", "/api/tai") => {
            let reply = tai_save(&mut stream, &head, leftover);
            let _ = send(&mut stream, reply);
            return;
        }
        ("PUT", "/api/image") => {
            let reply = image(&mut stream, &head, leftover, sender);
            let _ = send(&mut stream, reply);
            return;
        }
        _ => {}
    }
    let reply = route(&head, sender);
    let _ = send(&mut stream, reply);
}

fn send(stream: &mut TcpStream, (code, kind, body): Reply) -> std::io::Result<()> {
    stream.write_all(proto::response_head(code, kind, body.len() as u64, None).as_bytes())?;
    stream.write_all(&body)?;
    stream.flush()
}

fn route(head: &Head, sender: &Sender<Event>) -> Reply {
    match (head.method.as_str(), head.path.as_str()) {
        ("GET", "/api/info") => info(),
        ("GET", "/api/library") => library(),
        ("GET", "/api/settings") => settings(),
        ("GET", "/api/ls") => list(head),
        ("GET", "/api/job") => job_state(),
        ("GET", "/api/tai") => tai_state(),
        ("POST", "/api/tai/backup") => tai_backup(head),
        ("POST", "/api/tai/restore") => tai_restore(head),
        ("POST", "/api/rm") => remove(head, sender),
        ("POST", "/api/mkdir") => make_folder(head),
        ("POST", "/api/install") => install(head, sender),
        ("POST", "/api/work") => work(head, sender),
        ("POST", "/api/cancel") => {
            super::gamework::iso_cancel();
            ok()
        }
        _ => fail(404, "not found"),
    }
}

fn info() -> Reply {
    let (free, total) = super::storage::space().unwrap_or((0, 0));
    json(format!("{{\"version\":{},\"free\":{free},\"total\":{total},\"data\":{}}}", proto::json_str(env!("CARGO_PKG_VERSION")), proto::json_str(DATA)))
}

/// The installed apps and the disc images on the card.
fn library() -> Reply {
    let mut apps: Vec<(String, String)> = Vec::new();
    if let Ok(entries) = fs::read_dir("ux0:app") {
        for entry in entries.flatten().take(APPS_MAX) {
            let Some(id) = entry.file_name().to_str().map(String::from) else { continue };
            if !super::installed::valid_title_id(&id) {
                continue;
            }
            let title = fs::read(format!("ux0:app/{id}/sce_sys/param.sfo")).ok().and_then(|sfo| super::installed::sfo_string(&sfo, "TITLE")).unwrap_or_default().replace('\n', " ");
            apps.push((id, title));
        }
    }
    apps.sort_by(|a, b| a.1.to_lowercase().cmp(&b.1.to_lowercase()).then_with(|| a.0.cmp(&b.0)));
    let mut body = String::from("{\"apps\":[");
    for (at, (id, title)) in apps.iter().enumerate() {
        if at > 0 {
            body.push(',');
        }
        body.push_str(&format!("{{\"id\":{},\"title\":{}}}", proto::json_str(id), proto::json_str(title)));
    }
    body.push_str("],\"discs\":[");
    let mut first = true;
    for folder in ["ux0:pspemu/ISO", "ux0:ISO"] {
        let Ok(entries) = fs::read_dir(folder) else { continue };
        let mut files: Vec<(String, u64)> = entries
            .flatten()
            .filter_map(|entry| {
                let name = entry.file_name().into_string().ok()?;
                let lower = name.to_ascii_lowercase();
                (lower.ends_with(".iso") || lower.ends_with(".cso")).then(|| (name, entry.metadata().map_or(0, |m| m.len())))
            })
            .collect();
        files.sort();
        for (name, size) in files {
            if !first {
                body.push(',');
            }
            first = false;
            body.push_str(&format!("{{\"path\":{},\"name\":{},\"size\":{size}}}", proto::json_str(&format!("{folder}/{name}")), proto::json_str(&name)));
        }
    }
    body.push_str("]}");
    json(body)
}

/// The app's own settings files, as text, to read.
fn settings() -> Reply {
    let mut body = String::from("{\"files\":{");
    let mut first = true;
    for name in shelf_core::host::SAVED_FILES {
        let path = format!("{DATA}/{name}");
        if !proto::readable(&path) {
            continue;
        }
        let Ok(text) = fs::read_to_string(&path) else { continue };
        if text.len() > 64 * 1024 {
            continue;
        }
        if !first {
            body.push(',');
        }
        first = false;
        body.push_str(&format!("{}:{}", proto::json_str(name), proto::json_str(&text)));
    }
    body.push_str("}}");
    json(body)
}

fn list(head: &Head) -> Reply {
    let Some(path) = head.get("path").and_then(proto::safe_path) else { return fail(400, "path") };
    let Ok(entries) = fs::read_dir(&path) else { return fail(404, "not a folder") };
    let mut found: Vec<(bool, String, u64)> = entries
        .flatten()
        .take(LIST_MAX)
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            let meta = entry.metadata().ok()?;
            Some((meta.is_dir(), name, meta.len()))
        })
        .collect();
    found.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.to_lowercase().cmp(&b.1.to_lowercase())));
    let mut body = format!("{{\"path\":{},\"writable\":{},\"entries\":[", proto::json_str(&path), proto::writable(&format!("{path}/x")));
    for (at, (dir, name, size)) in found.iter().enumerate() {
        if at > 0 {
            body.push(',');
        }
        body.push_str(&format!("{{\"n\":{},\"d\":{},\"s\":{size}}}", proto::json_str(name), u8::from(*dir)));
    }
    body.push_str("]}");
    json(body)
}

/// A file in the browser's hands.
fn download(stream: &mut TcpStream, head: &Head) {
    let Some(path) = head.get("path").and_then(proto::safe_path).filter(|path| proto::readable(path)) else {
        let _ = send(stream, fail(403, "path"));
        return;
    };
    let Ok(mut file) = fs::File::open(&path) else {
        let _ = send(stream, fail(404, "no file"));
        return;
    };
    let Ok(meta) = file.metadata() else {
        let _ = send(stream, fail(404, "no file"));
        return;
    };
    if !meta.is_file() {
        let _ = send(stream, fail(400, "not a file"));
        return;
    }
    let name = path.rsplit('/').next().unwrap_or("file");
    if stream.write_all(proto::response_head(200, "application/octet-stream", meta.len(), Some(name)).as_bytes()).is_err() {
        return;
    }
    let mut buffer = vec![0u8; CHUNK];
    let mut left = meta.len();
    while left > 0 {
        let want = (left as usize).min(CHUNK);
        match file.read(&mut buffer[..want]) {
            Ok(0) | Err(_) => return,
            Ok(n) => {
                if stream.write_all(&buffer[..n]).is_err() {
                    return;
                }
                left -= n as u64;
            }
        }
    }
}

/// Move `length` bytes of the request body (`leftover` read with the head
/// first) into `path.part` and give it the name when it is whole.
fn receive(stream: &mut TcpStream, mut leftover: Vec<u8>, length: u64, path: &str, check: impl Fn(&[u8]) -> bool) -> Result<(), (u16, &'static str)> {
    if super::storage::space().is_some_and(|(free, _)| free < length.saturating_add(SPACE_KEEP)) {
        return Err((507, "not enough space"));
    }
    if let Some((folder, _)) = path.rsplit_once('/') {
        if fs::create_dir_all(folder).is_err() {
            return Err((500, "folder"));
        }
    }
    let part = format!("{path}.part");
    let written: Result<(), (u16, &'static str)> = (|| {
        let mut file = std::io::BufWriter::with_capacity(CHUNK, fs::File::create(&part).map_err(|_| (500, "create"))?);
        let mut left = length;
        let mut first = true;
        leftover.truncate(length as usize);
        let mut buffer = vec![0u8; CHUNK];
        let mut pending = Some(leftover);
        while left > 0 {
            let bytes: &[u8] = match pending.take() {
                Some(bytes) if !bytes.is_empty() => {
                    buffer[..bytes.len()].copy_from_slice(&bytes);
                    let n = bytes.len();
                    &buffer[..n]
                }
                _ => {
                    let want = (left as usize).min(CHUNK);
                    match stream.read(&mut buffer[..want]) {
                        Ok(0) | Err(_) => return Err((400, "upload cut short")),
                        Ok(n) => &buffer[..n],
                    }
                }
            };
            if first {
                if !check(bytes) {
                    return Err((400, "wrong file type"));
                }
                first = false;
            }
            file.write_all(bytes).map_err(|_| (507, "write"))?;
            left -= bytes.len() as u64;
        }
        if first && !check(&[]) {
            return Err((400, "wrong file type"));
        }
        let file = file.into_inner().map_err(|_| (507, "write"))?;
        let _ = file.sync_all();
        Ok(())
    })();
    if let Err(error) = written {
        let _ = fs::remove_file(&part);
        return Err(error);
    }
    let _ = fs::remove_file(path);
    if fs::rename(&part, path).is_err() {
        let _ = fs::remove_file(&part);
        return Err((500, "rename"));
    }
    Ok(())
}

fn upload(stream: &mut TcpStream, head: &Head, leftover: Vec<u8>, sender: &Sender<Event>) -> Reply {
    let Some(path) = head.get("path").and_then(proto::safe_path).filter(|path| proto::writable(path)) else { return fail(403, "path") };
    if !proto::plain_name(path.rsplit('/').next().unwrap_or("")) || path.to_ascii_lowercase().ends_with(".part") {
        return fail(400, "name");
    }
    match receive(stream, leftover, head.length, &path, |_| true) {
        Ok(()) => {
            log_line(&format!("web: received {path}, {} bytes", head.length));
            changed(&path, sender);
            ok()
        }
        Err((code, why)) => fail(code, why),
    }
}

/// A picture for a title: its box art or its backdrop.
fn image(stream: &mut TcpStream, head: &Head, leftover: Vec<u8>, sender: &Sender<Event>) -> Reply {
    let Some(id) = head.get("id").filter(|id| super::installed::valid_title_id(id)) else { return fail(400, "title id") };
    let backdrop = match head.get("kind") {
        Some("backdrop") => true,
        Some("art") => false,
        _ => return fail(400, "kind"),
    };
    if head.length == 0 || head.length > IMAGE_MAX {
        return fail(413, "picture size");
    }
    let folder = format!("{DATA}/{}", if backdrop { "backdrops" } else { "art" });
    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    let name = format!("{id}-{stamp}.png");
    let path = format!("{folder}/{name}");
    if let Err((code, why)) = receive(stream, leftover, head.length, &path, |first| first.is_empty() || first.starts_with(&PNG_SIGNATURE)) {
        return fail(code, why);
    }
    // A title keeps the newest file only.
    if let Ok(entries) = fs::read_dir(&folder) {
        for entry in entries.flatten() {
            if let Some(old) = entry.file_name().to_str() {
                if old != name && old.starts_with(&format!("{id}-")) && old.ends_with(".png") {
                    let _ = fs::remove_file(format!("{folder}/{old}"));
                }
            }
        }
    }
    log_line(&format!("web: picture {path} for {id}"));
    let _ = sender.send(Event::WebImage { id: id.to_string(), backdrop, path });
    ok()
}

/// A change the library shows: a disc image came or went.
fn changed(path: &str, sender: &Sender<Event>) {
    let lower = path.to_ascii_lowercase();
    if lower.ends_with(".iso") || lower.ends_with(".cso") {
        let _ = sender.send(Event::WebChanged);
    }
}

fn remove(head: &Head, sender: &Sender<Event>) -> Reply {
    let Some(path) = head.get("path").and_then(proto::safe_path).filter(|path| proto::writable(path)) else { return fail(403, "path") };
    // The app's data folder stays; what is inside it can go.
    if path == DATA {
        return fail(403, "path");
    }
    let Ok(meta) = fs::metadata(&path) else { return fail(404, "no file") };
    let done = if meta.is_dir() { fs::remove_dir_all(&path) } else { fs::remove_file(&path) };
    match done {
        Ok(()) => {
            log_line(&format!("web: removed {path}"));
            changed(&path, sender);
            ok()
        }
        Err(_) => fail(500, "remove"),
    }
}

fn make_folder(head: &Head) -> Reply {
    let Some(path) = head.get("path").and_then(proto::safe_path).filter(|path| proto::writable(&format!("{path}/x"))) else { return fail(403, "path") };
    match fs::create_dir_all(&path) {
        Ok(()) => ok(),
        Err(_) => fail(500, "folder"),
    }
}

/// Run `work` as the one job; false while another runs.
fn start_job(name: &str, work: impl FnOnce() -> Result<String, String> + Send + 'static) -> bool {
    if !super::gamework::begin() {
        return false;
    }
    if let Ok(mut job) = JOB.lock() {
        *job = Job { name: name.to_string(), state: JobState::Running };
    }
    let name = name.to_string();
    let spawned = std::thread::Builder::new().name("shelf-web-job".into()).stack_size(256 * 1024).spawn(move || {
        let result = work();
        log_line(&format!("web: {name}: {}", match &result {
            Ok(done) => format!("done {done}"),
            Err(why) => format!("failed {why}"),
        }));
        if let Ok(mut job) = JOB.lock() {
            job.state = JobState::Done(result);
        }
        super::gamework::end();
    });
    if spawned.is_err() {
        super::gamework::end();
        if let Ok(mut job) = JOB.lock() {
            job.state = JobState::Done(Err(String::from("thread")));
        }
    }
    true
}

fn install(head: &Head, sender: &Sender<Event>) -> Reply {
    let Some(path) = head.get("path").and_then(proto::safe_path).filter(|path| path.to_ascii_lowercase().ends_with(".vpk")) else { return fail(400, "path") };
    let sender = sender.clone();
    let started = start_job("install", move || {
        let result = super::vpk::install(&path);
        let _ = sender.send(Event::VpkInstalled(path, result.clone()));
        result
    });
    if started { ok() } else { fail(409, "busy") }
}

fn work(head: &Head, sender: &Sender<Event>) -> Reply {
    let Some(path) = head.get("path").and_then(proto::safe_path).filter(|path| proto::writable(path)) else { return fail(403, "path") };
    let level: u8 = head.get("level").and_then(|level| level.parse().ok()).unwrap_or(1);
    let sender = sender.clone();
    let started = match head.get("op") {
        Some("compress") => start_job("compress", move || {
            let result = super::gamework::compress_file(&path, level).map(|saved| saved.to_string());
            let _ = sender.send(Event::WebChanged);
            result
        }),
        Some("decompress") => start_job("decompress", move || {
            let result = super::gamework::decompress_file(&path).map(|more| more.to_string());
            let _ = sender.send(Event::WebChanged);
            result
        }),
        _ => return fail(400, "op"),
    };
    if started { ok() } else { fail(409, "busy") }
}

fn job_state() -> Reply {
    let percent = super::gamework::iso_progress().map_or(-1, i32::from);
    let Ok(job) = JOB.lock() else { return fail(500, "job") };
    let (state, result) = match &job.state {
        JobState::Idle => ("idle", String::new()),
        JobState::Running => ("running", String::new()),
        JobState::Done(Ok(text)) => ("done", text.clone()),
        JobState::Done(Err(why)) => ("error", why.clone()),
    };
    json(format!("{{\"name\":{},\"state\":\"{state}\",\"percent\":{percent},\"result\":{}}}", proto::json_str(&job.name), proto::json_str(&result)))
}

// The tai config: two files, named by a key and never by a path.

const TAI_FILES: [(&str, &str); 2] = [("ur0", "ur0:tai/config.txt"), ("ux0", "ux0:tai/config.txt")];
/// Backups kept; the oldest go first.
const TAI_BACKUPS_MAX: usize = 40;

fn tai_backup_dir() -> String {
    format!("{DATA}/backup/tai")
}

fn tai_path(key: Option<&str>) -> Option<&'static str> {
    TAI_FILES.iter().find(|(name, _)| Some(*name) == key).map(|(_, path)| *path)
}

fn unix_seconds() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Write through `<path>.part`.
fn write_whole(path: &str, bytes: &[u8]) -> Result<(), String> {
    let part = format!("{path}.part");
    fs::write(&part, bytes).map_err(|error| format!("{part}: {error}"))?;
    let _ = fs::remove_file(path);
    fs::rename(&part, path).map_err(|error| {
        let _ = fs::remove_file(&part);
        format!("{path}: {error}")
    })
}

/// Copy the config to the backup folder as `<key>-<seconds>.txt` (or
/// `<key>-auto-<seconds>.txt`); the name. The oldest beyond the limit go.
fn tai_copy(key: &str, path: &str, automatic: bool) -> Result<String, String> {
    let bytes = fs::read(path).map_err(|error| format!("{path}: {error}"))?;
    let dir = tai_backup_dir();
    fs::create_dir_all(&dir).map_err(|error| format!("{dir}: {error}"))?;
    let mut name = format!("{key}-{}{}.txt", if automatic { "auto-" } else { "" }, unix_seconds());
    // Two in one second keep both.
    let mut n = 1;
    while fs::metadata(format!("{dir}/{name}")).is_ok() {
        name = format!("{key}-{}{}-{n}.txt", if automatic { "auto-" } else { "" }, unix_seconds());
        n += 1;
    }
    write_whole(&format!("{dir}/{name}"), &bytes)?;
    let mut all = tai_backups();
    if all.len() > TAI_BACKUPS_MAX {
        all.sort_by_key(|(_, modified, _)| *modified);
        for (old, _, _) in all.iter().take(all.len() - TAI_BACKUPS_MAX) {
            let _ = fs::remove_file(format!("{dir}/{old}"));
        }
    }
    log_line(&format!("web: tai backup {name} ({} bytes)", bytes.len()));
    Ok(name)
}

/// The backups: name, modified time, size.
fn tai_backups() -> Vec<(String, u64, u64)> {
    let Ok(entries) = fs::read_dir(tai_backup_dir()) else { return Vec::new() };
    entries
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name().into_string().ok()?;
            if !name.ends_with(".txt") {
                return None;
            }
            let meta = entry.metadata().ok()?;
            let modified = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs());
            Some((name, modified, meta.len()))
        })
        .collect()
}

fn tai_state() -> Reply {
    let mut body = String::from("{\"files\":[");
    for (at, (key, path)) in TAI_FILES.iter().enumerate() {
        if at > 0 {
            body.push(',');
        }
        let text = fs::read(path).ok().map(|bytes| String::from_utf8_lossy(&bytes).into_owned());
        body.push_str(&format!("{{\"key\":\"{key}\",\"path\":{},\"exists\":{}", proto::json_str(path), text.is_some()));
        if let Some(text) = text {
            body.push_str(&format!(",\"text\":{}", proto::json_str(&text)));
        }
        body.push('}');
    }
    // taiHEN reads ux0: first when it has a config.
    let in_use = if fs::metadata("ux0:tai/config.txt").is_ok_and(|m| m.is_file()) { "ux0" } else { "ur0" };
    let mut backups = tai_backups();
    backups.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| b.0.cmp(&a.0)));
    body.push_str(&format!("],\"inUse\":\"{in_use}\",\"backups\":["));
    for (at, (name, modified, size)) in backups.iter().enumerate() {
        if at > 0 {
            body.push(',');
        }
        body.push_str(&format!("{{\"name\":{},\"time\":{modified},\"size\":{size}}}", proto::json_str(name)));
    }
    body.push_str("]}");
    json(body)
}

fn tai_backup(head: &Head) -> Reply {
    let key = head.get("file");
    let Some(path) = tai_path(key) else { return fail(400, "file") };
    match tai_copy(key.unwrap_or(""), path, false) {
        Ok(name) => json(format!("{{\"ok\":true,\"name\":{}}}", proto::json_str(&name))),
        Err(why) => fail(500, &why),
    }
}

fn warnings_json(report: &super::taiconfig::Report) -> String {
    let list = |items: &[String]| items.iter().map(|item| proto::json_str(item)).collect::<Vec<_>>().join(",");
    format!("\"errors\":[{}],\"warnings\":[{}]", list(&report.errors), list(&report.warnings))
}

/// Put `text` in the config: the current file is backed up first, the new
/// one goes through `.part` and is read back; a copy that differs is undone.
fn tai_write(key: &str, path: &str, text: &str) -> Result<(), String> {
    if fs::metadata(path).is_ok() {
        tai_copy(key, path, true)?;
    }
    let original = fs::read(path).ok();
    if let Some(folder) = path.rsplit_once('/').map(|(folder, _)| folder) {
        let _ = fs::create_dir_all(folder);
    }
    write_whole(path, text.as_bytes())?;
    if fs::read(path).ok().as_deref() != Some(text.as_bytes()) {
        if let Some(original) = original {
            let _ = write_whole(path, &original);
        }
        return Err(format!("{path} did not read back as written"));
    }
    log_line(&format!("web: tai config {path} written ({} bytes)", text.len()));
    Ok(())
}

/// `PUT /api/tai?file=ur0|ux0[&dry=1]`: the body is the new text. With `dry`
/// only the findings come back.
fn tai_save(stream: &mut TcpStream, head: &Head, leftover: Vec<u8>) -> Reply {
    let key = head.get("file");
    let Some(path) = tai_path(key) else { return fail(400, "file") };
    if head.length > super::taiconfig::MAX_BYTES as u64 {
        return fail(413, "file size");
    }
    let mut body = leftover;
    body.truncate(head.length as usize);
    let mut chunk = vec![0u8; CHUNK];
    while (body.len() as u64) < head.length {
        let want = ((head.length as usize) - body.len()).min(CHUNK);
        match stream.read(&mut chunk[..want]) {
            Ok(0) | Err(_) => return fail(400, "upload cut short"),
            Ok(n) => body.extend_from_slice(&chunk[..n]),
        }
    }
    let Ok(text) = String::from_utf8(body) else { return fail(400, "not UTF-8 text") };
    let report = super::taiconfig::check(&text);
    let findings = report;
    if !findings.errors.is_empty() {
        return (400, "application/json; charset=utf-8", format!("{{\"error\":\"errors\",{}}}", warnings_json(&findings)).into_bytes());
    }
    if head.get("dry") == Some("1") {
        return json(format!("{{\"ok\":true,{}}}", warnings_json(&findings)));
    }
    match tai_write(key.unwrap_or(""), path, &text) {
        Ok(()) => json(format!("{{\"ok\":true,{}}}", warnings_json(&findings))),
        Err(why) => fail(500, &why),
    }
}

/// `POST /api/tai/restore?file=ur0|ux0&name=<backup>`.
fn tai_restore(head: &Head) -> Reply {
    let key = head.get("file");
    let Some(path) = tai_path(key) else { return fail(400, "file") };
    let Some(name) = head.get("name").filter(|name| proto::plain_name(name) && name.ends_with(".txt")) else { return fail(400, "name") };
    let Ok(bytes) = fs::read(format!("{}/{name}", tai_backup_dir())) else { return fail(404, "no backup") };
    let Ok(text) = String::from_utf8(bytes) else { return fail(400, "not UTF-8 text") };
    let report = super::taiconfig::check(&text);
    if !report.errors.is_empty() {
        let findings = report;
        return (400, "application/json; charset=utf-8", format!("{{\"error\":\"errors\",{}}}", warnings_json(&findings)).into_bytes());
    }
    match tai_write(key.unwrap_or(""), path, &text) {
        Ok(()) => ok(),
        Err(why) => fail(500, &why),
    }
}
