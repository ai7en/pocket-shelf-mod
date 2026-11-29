//! Shrink, Delete and Delete with data for an installed game (the editor's
//! three rows). Each runs on a worker thread: a game's folder holds
//! thousands of files, and the uninstall waits for the system.
//!
//! - **Shrink** follows ONEMenu's Shrink Game: it removes the game's manual
//!   (`ux0:app/<id>/sce_sys/manual`) and every file of `ux0:app/<id>` that
//!   also exists, at the same path, in `ux0:patch/<id>` or `ux0:rePatch/<id>`.
//!   `sce_sys`, `eboot.bin` and `sce_module` of the base game stay: the
//!   system reads them whether or not a patch replaces them. A game shrunk
//!   against `ux0:rePatch` does not start without the rePatch plugin.
//! - **Delete** uninstalls the bubble and the game through the system's
//!   promoter (`scePromoterUtilityDeletePkg`, the call the updater's cleanup
//!   uses), after closing the game when it runs.
//! - **Back up saves** copies `ux0:user/00/savedata/<id>` to `backup/savedata/<id>`
//!   in the data folder, replacing the last copy after the new one is whole.
//! - **Compress ISO** writes `ISO/<name>.cso.part` from `ISO/<name>.iso`
//!   (`cso.rs`, two threads), reads the part file back through the image
//!   reader and compares every block's crc32 with the source's, renames it to
//!   `<name>.cso` and deletes the ISO. A failure or a cancel removes the part
//!   file and leaves the ISO.
//! - **Delete with data** also deletes `ux0:data/<id>` and `ux0:rePatch/<id>`.
//!   A homebrew that keeps its data under another name leaves that folder.

use std::ffi::CString;
use std::fs;
use std::io::BufReader;
use std::sync::atomic::{AtomicBool, AtomicU8, Ordering};

use shelf_core::host::GameWork;

use crate::host::log_line;

/// Where the files a patch replaces can be, beside `ux0:app`.
const PATCH_ROOTS: [&str; 2] = ["ux0:patch", "ux0:rePatch"];
/// Paths of the base game that stay, whatever a patch holds.
const KEEP: [&str; 3] = ["sce_sys", "eboot.bin", "sce_module"];

/// One job runs at a time.
static BUSY: AtomicBool = AtomicBool::new(false);

/// Percent of a running ISO compression; [`IDLE`] when none runs.
static PERCENT: AtomicU8 = AtomicU8::new(IDLE);
const IDLE: u8 = u8::MAX;
/// Set to stop a running ISO compression.
static CANCEL: AtomicBool = AtomicBool::new(false);
/// Deflate level and threads of the ISO compression.
const CSO_LEVEL: u8 = 1;
const CSO_THREADS: usize = 3;
/// Share of the percent the compression takes; the check of the copy takes the rest.
const COMPRESS_SHARE: u64 = 90;

/// How far the ISO compression has come, in percent.
pub fn iso_progress() -> Option<u8> {
    Some(PERCENT.load(Ordering::Relaxed)).filter(|percent| *percent != IDLE)
}

/// Stop the running ISO compression.
pub fn iso_cancel() {
    CANCEL.store(true, Ordering::Relaxed);
}

/// Take the busy flag; false while a job runs.
pub fn begin() -> bool {
    !BUSY.swap(true, Ordering::AcqRel)
}

/// Release the busy flag.
pub fn end() {
    BUSY.store(false, Ordering::Release);
}

/// A title id is nine ASCII letters or digits (`PCSA00069`, `VITASHELL`);
/// anything else never becomes part of a path here.
pub(super) fn valid_id(id: &str) -> bool {
    id.len() == 9 && id.bytes().all(|b| b.is_ascii_alphanumeric())
}

/// Do the work; the bytes freed (0 for a delete), or what failed.
pub fn run(id: &str, work: GameWork, data: &str) -> Result<u64, String> {
    if !valid_id(id) {
        return Err(String::from("title id"));
    }
    // The disc image work takes the deflate level where the others take a folder.
    let level: u8 = if work == GameWork::CompressIso { data.parse().unwrap_or(CSO_LEVEL).clamp(1, 9) } else { CSO_LEVEL };
    let data = if matches!(work, GameWork::CompressIso | GameWork::DecompressCso) { String::new() } else { data_folder(id, data)? };
    if id == super::installed::SELF_TITLE_ID {
        return Err(String::from("this app"));
    }
    // Each step goes to the log before it runs, so a hang or a power-off
    // leaves the last step in the file.
    log_line(&format!("game work {work:?} {id}: start"));
    let result = match work {
        GameWork::Shrink => shrink(id),
        GameWork::BackupSaves => backup_saves(id),
        GameWork::Delete => uninstall(id).map(|()| 0),
        GameWork::CompressIso => compress_iso(id, level),
        GameWork::DecompressCso => decompress_cso(id),
        GameWork::DeleteWithData => {
            uninstall(id)?;
            for folder in [format!("ux0:data/{data}"), format!("ux0:rePatch/{id}")] {
                if fs::metadata(&folder).is_ok() {
                    log_line(&format!("game work {work:?} {id}: removing {folder}"));
                    let removed = fs::remove_dir_all(&folder);
                    log_line(&format!("game work {work:?} {id}: {folder} -> {}", if removed.is_ok() { "removed" } else { "failed" }));
                    removed.map_err(|_| format!("remove {folder}"))?;
                } else {
                    log_line(&format!("game work {work:?} {id}: {folder} not there"));
                }
            }
            Ok(0)
        }
    };
    match &result {
        Ok(bytes) => log_line(&format!("game work {work:?} {id}: done, {bytes} bytes freed")),
        Err(error) => log_line(&format!("game work {work:?} {id}: failed: {error}")),
    }
    result
}

/// Compress the game's `.iso` to a `.cso` beside it and delete the ISO once
/// the copy reads back equal. The bytes saved.
fn compress_iso(id: &str, level: u8) -> Result<u64, String> {
    let rel = unsafe { super::installed::iso_image(id) }.ok_or_else(|| String::from("no image"))?;
    compress_file(&super::pspemu::on_stick(&rel), level)
}

/// [`compress_iso`] for the image file at `source` (the web interface names
/// a file, not a title). The caller holds the busy flag.
pub fn compress_file(source: &str, level: u8) -> Result<u64, String> {
    if !source.to_ascii_lowercase().ends_with(".iso") {
        return Err(String::from("not an iso"));
    }
    let source = source.to_string();
    let level = level.clamp(1, 9);
    log_line(&format!("compress {source}: start"));
    let stem = &source[..source.len() - ".iso".len()];
    let (target, part) = (format!("{stem}.cso"), format!("{stem}.cso.part"));
    if fs::metadata(&target).is_ok() {
        return Err(String::from("cso exists"));
    }
    let total = fs::metadata(&source).map_err(|_| String::from("open"))?.len();
    if total == 0 {
        return Err(String::from("empty image"));
    }
    // The size of the copy is not known before: a game rarely halves, and a
    // write that fails for room is cleaned up below.
    if super::storage::space().is_some_and(|(free, _)| free < total / 2 + 32 * 1024 * 1024) {
        return Err(String::from("not enough space"));
    }
    PERCENT.store(0, Ordering::Relaxed);
    CANCEL.store(false, Ordering::Relaxed);
    let checked = compress_and_check(&source, &part, total, level);
    PERCENT.store(IDLE, Ordering::Relaxed);
    if let Err(error) = checked {
        let _ = fs::remove_file(&part);
        return Err(error);
    }
    if fs::rename(&part, &target).is_err() {
        let _ = fs::remove_file(&part);
        return Err(String::from("rename"));
    }
    let packed = fs::metadata(&target).map(|meta| meta.len()).unwrap_or(total);
    if fs::remove_file(&source).is_err() {
        // Two images of one game would both be listed.
        let _ = fs::remove_file(&target);
        return Err(String::from("remove iso"));
    }
    Ok(total.saturating_sub(packed))
}

/// Unpack the game's `.cso` to an `.iso` beside it and delete the CSO once
/// the ISO has the size the header names. The bytes the ISO takes more.
fn decompress_cso(id: &str) -> Result<u64, String> {
    let rel = unsafe { super::installed::cso_image(id) }.ok_or_else(|| String::from("no image"))?;
    decompress_file(&super::pspemu::on_stick(&rel))
}

/// [`decompress_cso`] for the image file at `source`. The caller holds the
/// busy flag.
pub fn decompress_file(source: &str) -> Result<u64, String> {
    use super::iso::Cso;
    if !source.to_ascii_lowercase().ends_with(".cso") {
        return Err(String::from("not a cso"));
    }
    let source = source.to_string();
    let stem = &source[..source.len() - ".cso".len()];
    let (target, part) = (format!("{stem}.iso"), format!("{stem}.iso.part"));
    if fs::metadata(&target).is_ok() {
        return Err(String::from("iso exists"));
    }
    let mut image = Cso::open(BufReader::with_capacity(256 * 1024, fs::File::open(&source).map_err(|_| String::from("open"))?))?;
    let total = image.total;
    if super::storage::space().is_some_and(|(free, _)| free < total + 32 * 1024 * 1024) {
        return Err(String::from("not enough space"));
    }
    PERCENT.store(0, Ordering::Relaxed);
    CANCEL.store(false, Ordering::Relaxed);
    let written = (|| {
        let mut output = std::io::BufWriter::with_capacity(256 * 1024, fs::File::create(&part).map_err(|_| String::from("create"))?);
        super::cso::decompress(&mut image, total, &mut output, &mut |done| {
            PERCENT.store((done * 100 / total).min(100) as u8, Ordering::Relaxed);
            !CANCEL.load(Ordering::Relaxed)
        })?;
        let file = output.into_inner().map_err(|_| String::from("writeIso"))?;
        let _ = file.sync_all();
        let size = file.metadata().map(|meta| meta.len()).unwrap_or(0);
        if size == total { Ok(()) } else { Err(String::from("shortIso")) }
    })();
    PERCENT.store(IDLE, Ordering::Relaxed);
    if let Err(error) = written {
        let _ = fs::remove_file(&part);
        return Err(error);
    }
    if fs::rename(&part, &target).is_err() {
        let _ = fs::remove_file(&part);
        return Err(String::from("rename"));
    }
    let packed = fs::metadata(&source).map(|meta| meta.len()).unwrap_or(0);
    if fs::remove_file(&source).is_err() {
        let _ = fs::remove_file(&target);
        return Err(String::from("remove cso"));
    }
    Ok(total.saturating_sub(packed))
}

/// Write `part` from `source` and compare it with the source block by block.
fn compress_and_check(source: &str, part: &str, total: u64, level: u8) -> Result<(), String> {
    use super::iso::Sectors;
    let input = fs::File::open(source).map_err(|_| String::from("open"))?;
    let output = fs::File::create(part).map_err(|_| String::from("create"))?;
    let mut input = BufReader::with_capacity(256 * 1024, input);
    let mut output = std::io::BufWriter::with_capacity(256 * 1024, output);
    let crcs = super::cso::compress(&mut input, total, &mut output, level, CSO_THREADS, &mut |read| {
        PERCENT.store((read * COMPRESS_SHARE / total).min(COMPRESS_SHARE) as u8, Ordering::Relaxed);
        !CANCEL.load(Ordering::Relaxed)
    })?;
    let file = output.into_inner().map_err(|_| String::from("writeCso"))?;
    let _ = file.sync_all();
    drop(file);
    let mut image = super::iso::Cso::open(BufReader::with_capacity(256 * 1024, fs::File::open(part).map_err(|_| String::from("open"))?))?;
    let blocks = crcs.len() as u64;
    super::cso::verify(&mut |number, out| image.read(number, 1, out), &crcs, &mut |done| {
        PERCENT.store((COMPRESS_SHARE + done * (100 - COMPRESS_SHARE) / blocks).min(100) as u8, Ordering::Relaxed);
        !CANCEL.load(Ordering::Relaxed)
    })
}

/// The folder of `ux0:data` a title's files are in: the title id, or the name
/// the user chose. A name is one path component and never this app's own
/// data folder.
fn data_folder(id: &str, chosen: &str) -> Result<String, String> {
    if chosen.is_empty() {
        return Ok(id.to_string());
    }
    let own = crate::host::DATA.rsplit('/').next().unwrap_or("");
    if !shelf_core::shelf::datadir::valid_folder(chosen) || chosen.eq_ignore_ascii_case(own) || chosen.eq_ignore_ascii_case("PocketShelf") || chosen.eq_ignore_ascii_case("RetroShelf") {
        return Err(String::from("data folder"));
    }
    Ok(chosen.to_string())
}

/// The folders of `ux0:data`, by name.
pub fn data_folders() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir("ux0:data")
        .map(|entries| entries.flatten().filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).filter_map(|entry| entry.file_name().into_string().ok()).collect())
        .unwrap_or_default();
    names.sort();
    names
}

/// The bytes in `ux0:app/<id>`, `ux0:data/<id>` and `ux0:rePatch/<id>`, `None` for a folder
/// that does not exist. Walks every file: worker thread only.
pub fn folder_sizes(id: &str, data: &str) -> shelf_core::host::FolderSizes {
    let Ok(data) = data_folder(id, data) else { return Default::default() };
    if !valid_id(id) {
        return Default::default();
    }
    let size = |root: &str| {
        let folder = if root == "ux0:data" { format!("{root}/{data}") } else { format!("{root}/{id}") };
        fs::metadata(&folder).ok()?;
        let mut found = Vec::new();
        files(&folder, "", &mut found);
        Some(found.iter().map(|(_, bytes)| bytes).sum::<u64>())
    };
    let image = unsafe { super::installed::iso_image(id).or_else(|| super::installed::cso_image(id)) }.and_then(|rel| fs::metadata(super::pspemu::on_stick(&rel)).ok()).map(|meta| meta.len());
    shelf_core::host::FolderSizes { app: size("ux0:app"), data: size("ux0:data"), repatch: size("ux0:rePatch"), savedata: size("ux0:user/00/savedata"), image }
}

/// Copy `ux0:user/00/savedata/<id>` to `<data>/backup/savedata/<id>`, replacing the
/// last copy only after the new one is complete. The bytes copied.
fn backup_saves(id: &str) -> Result<u64, String> {
    let src = format!("ux0:user/00/savedata/{id}");
    fs::metadata(&src).map_err(|_| String::from("no saves"))?;
    let mut found = Vec::new();
    files(&src, "", &mut found);
    let total: u64 = found.iter().map(|(_, bytes)| bytes).sum();
    // The copy sits on the same card: it needs its size and some room.
    if super::storage::space().is_some_and(|(free, _)| free < total + 16 * 1024 * 1024) {
        return Err(String::from("not enough space"));
    }
    let root = format!("{}/backup/savedata", crate::host::DATA);
    let (new, last) = (format!("{root}/{id}.new"), format!("{root}/{id}"));
    if fs::metadata(&new).is_ok() {
        fs::remove_dir_all(&new).map_err(|_| String::from("remove old temp"))?;
    }
    for (rel, bytes) in &found {
        let to = format!("{new}/{rel}");
        if let Some((dir, _)) = to.rsplit_once('/') {
            fs::create_dir_all(dir).map_err(|_| format!("create {dir}"))?;
        }
        let copied = fs::copy(format!("{src}/{rel}"), &to).map_err(|_| format!("copy {rel}"))?;
        if copied != *bytes {
            return Err(format!("size of {rel}"));
        }
    }
    // The new copy is whole; only now does it take the last one's place.
    fs::create_dir_all(&new).map_err(|_| String::from("create backup"))?;
    if fs::metadata(&last).is_ok() {
        fs::remove_dir_all(&last).map_err(|_| String::from("remove last copy"))?;
    }
    fs::rename(&new, &last).map_err(|_| String::from("rename backup"))?;
    Ok(total)
}

fn uninstall(id: &str) -> Result<(), String> {
    let name = CString::new(id).map_err(|_| String::from("title id"))?;
    unsafe {
        log_line(&format!("game work {id}: closing the app"));
        super::installed::close_app(&name);
        let _promoter = super::update::Promoter::open()?;
        log_line(&format!("game work {id}: uninstalling through the promoter"));
        let code = vitasdk_sys::scePromoterUtilityDeletePkg(name.as_ptr());
        log_line(&format!("game work {id}: promoter returned 0x{:08x}", code as u32));
        if code < 0 {
            return Err(format!("uninstall 0x{:08x}", code as u32));
        }
    }
    // The promoter removes the app's folder; a leftover goes too.
    let app = format!("ux0:app/{id}");
    if fs::metadata(&app).is_ok() {
        let _ = fs::remove_dir_all(&app);
    }
    Ok(())
}

/// The files under `dir` as `(path relative to base, size)`, folders walked.
pub(super) fn files(base: &str, rel: &str, out: &mut Vec<(String, u64)>) {
    let dir = if rel.is_empty() { base.to_string() } else { format!("{base}/{rel}") };
    let Ok(entries) = fs::read_dir(&dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = if rel.is_empty() { name } else { format!("{rel}/{name}") };
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => files(base, &path, out),
            Ok(_) => out.push((path, entry.metadata().map(|m| m.len()).unwrap_or(0))),
            Err(_) => {}
        }
    }
}

fn shrink(id: &str) -> Result<u64, String> {
    let base = format!("ux0:app/{id}");
    if fs::metadata(&base).is_err() {
        return Err(String::from("not installed"));
    }
    let mut freed = 0u64;
    // The manual.
    let manual = format!("{base}/sce_sys/manual");
    if fs::metadata(&manual).is_ok() {
        let mut found = Vec::new();
        files(&manual, "", &mut found);
        freed += found.iter().map(|(_, size)| size).sum::<u64>();
        fs::remove_dir_all(&manual).map_err(|_| String::from("remove manual"))?;
    }
    // The files a patch replaces.
    let mut own = Vec::new();
    files(&base, "", &mut own);
    for root in PATCH_ROOTS {
        let patch = format!("{root}/{id}");
        if fs::metadata(&patch).is_err() {
            continue;
        }
        for (path, size) in &own {
            let top = path.split('/').next().unwrap_or("");
            if KEEP.contains(&top) {
                continue;
            }
            if fs::metadata(format!("{patch}/{path}")).is_ok_and(|m| m.is_file()) && fs::remove_file(format!("{base}/{path}")).is_ok() {
                freed += size;
            }
        }
    }
    Ok(freed)
}
