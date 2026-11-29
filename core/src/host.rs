//! What the app asks of the platform. The Vita implements it on the
//! system's calls; the desktop fakes it with sample data, as
//! the PocketJS preview did for Pocket Shelf 0.1.
//!
//! Slow work (scans, decoding, network) is asked for and answered later as
//! an [`Event`], so the frame loop never waits on it.

/// What the status bar shows; `None` for a reading the host cannot give.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct Status {
    pub hour: u8,
    pub minute: u8,
    /// The system's clock format; `None` when unknown (24-hour is then used).
    pub clock24: Option<bool>,
    /// Battery charge in percent.
    pub battery: Option<u8>,
    pub charging: bool,
    /// Wi-Fi signal in percent, 0 when not connected.
    pub wifi: Option<u8>,
    /// Whether Bluetooth is switched on in Settings.
    pub bluetooth: Option<bool>,
}

pub use crate::library::catalog::Game;

pub use crate::library::catalog::Emulators;
pub use crate::library::settings::Emulator;

/// One installed title as the host lists it.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct TitleInfo {
    pub id: String,
    pub title: String,
    /// `vita`, `psm`, `psp`, `psx` or `retro`.
    pub platform: String,
    /// A PSP or PS1 title with no bubble, started through Adrenaline.
    pub adrenaline: bool,
    /// A RetroArch game's console: its database name from the playlist
    /// (`Nintendo - Game Boy`).
    pub console: Option<String>,
    /// The apps that can start a game from a playlist or Emu4Vita++'s
    /// favourites.
    pub opens: Emulators,
    /// In Emu4Vita++'s favourites.
    pub emu_favorite: bool,
    /// What the game database says about it (`gamedb/known.tsv`).
    pub details: Option<crate::online::gamedb::Details>,
    /// Its game in Wikidata's tables. The Vita sends `wikidata/found.tsv`
    /// after the list instead ([`Event::WikidataMatched`]).
    pub wiki: Option<std::sync::Arc<crate::online::wikidata::Found>>,
    /// A RetroArch game's file, which folder categories go by.
    pub path: Option<String>,
    /// Found in a folder category's folder, not in a playlist: it is listed
    /// in that category and in no console's.
    pub in_folder: bool,
}

/// An RGBA picture.
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
    /// An icon's strongest color, `ACCENT_HAS_ALPHA | 0xRRGGBB`
    /// (`theme::box_colors`); None for other pictures.
    pub accent: Option<u32>,
    /// The part that shows, `[x, y, w, h]` in texels: for a picture fitted
    /// into a square with clear bars on two opposite sides (a PSP icon,
    /// 144×80; a RetroArch box art), the picture's own rectangle; else the
    /// whole picture. The selection ring and the icon box are drawn around
    /// this part.
    pub content: [u32; 4],
    /// A backdrop's blurred thumbnail, `BLUR_W`×`BLUR_H` RGBA, which the glass
    /// themes draw stretched under their panels; empty for any other picture.
    pub blur: Vec<u8>,
}

/// The size of [`Picture::blur`].
pub const BLUR_W: u32 = 48;
pub const BLUR_H: u32 = 27;

/// The picture reduced to `BLUR_W`×`BLUR_H` cells (every second texel of a
/// cell) and smoothed by a 3×3 average; a stretched bilinear copy of it reads
/// as a heavy blur of the picture.
pub fn blur_thumbnail(rgba: &[u8], w: u32, h: u32) -> Vec<u8> {
    let (w, h, bw, bh) = (w as usize, h as usize, BLUR_W as usize, BLUR_H as usize);
    if w < bw || h < bh || rgba.len() < w * h * 4 {
        return Vec::new();
    }
    let mut cells = vec![[0u32; 3]; bw * bh];
    for cy in 0..bh {
        for cx in 0..bw {
            let (x0, x1, y0, y1) = (cx * w / bw, (cx + 1) * w / bw, cy * h / bh, (cy + 1) * h / bh);
            let (mut sum, mut count) = ([0u32; 3], 0u32);
            for y in (y0..y1).step_by(2) {
                for x in (x0..x1).step_by(2) {
                    let at = (y * w + x) * 4;
                    sum[0] += rgba[at] as u32;
                    sum[1] += rgba[at + 1] as u32;
                    sum[2] += rgba[at + 2] as u32;
                    count += 1;
                }
            }
            let count = count.max(1);
            cells[cy * bw + cx] = [sum[0] / count, sum[1] / count, sum[2] / count];
        }
    }
    let mut out = Vec::with_capacity(bw * bh * 4);
    for cy in 0..bh {
        for cx in 0..bw {
            let (mut sum, mut count) = ([0u32; 3], 0u32);
            for y in cy.saturating_sub(1)..(cy + 2).min(bh) {
                for x in cx.saturating_sub(1)..(cx + 2).min(bw) {
                    for (c, s) in sum.iter_mut().enumerate() {
                        *s += cells[y * bw + x][c];
                    }
                    count += 1;
                }
            }
            out.extend_from_slice(&[(sum[0] / count) as u8, (sum[1] / count) as u8, (sum[2] / count) as u8, 255]);
        }
    }
    out
}

/// Texels with less alpha than this count as see-through (an antialiased
/// edge's faint texels do not widen the box).
const SHOWN_ALPHA: u8 = 16;

impl Picture {
    /// A picture with its `content` worked out: call it on the thread that
    /// decoded the picture, not in a frame (it reads every texel).
    pub fn new(w: u32, h: u32, rgba: Vec<u8>, accent: Option<u32>) -> Picture {
        let content = visible_box(&rgba, w, h);
        // Only a backdrop is big enough to be drawn under a panel.
        let blur = if w >= 256 && h >= 128 { blur_thumbnail(&rgba, w, h) } else { Vec::new() };
        Picture { w, h, rgba, accent, content, blur }
    }
}

/// `[x, y, w, h]` of the part of an RGBA picture that shows: the box
/// around its texels with alpha of at least `SHOWN_ALPHA` when that box
/// spans the picture's whole width or whole height (clear bars on two
/// opposite sides, as a fitted picture has). A round or shaped icon has
/// clear margins on every side and counts as whole, so its icon box stays
/// square.
pub fn visible_box(rgba: &[u8], w: u32, h: u32) -> [u32; 4] {
    let whole = [0, 0, w, h];
    let [x, y, bw, bh] = opaque_box(rgba, w, h);
    // Within 2% of an edge counts as reaching it (a scaled edge's faint
    // texels).
    let spans = |part: u32, all: u32| part * 50 >= all * 49;
    if spans(bw, w) && !spans(bh, h) {
        [0, y, w, bh]
    } else if spans(bh, h) && !spans(bw, w) {
        [x, 0, bw, h]
    } else {
        whole
    }
}

/// `[x, y, w, h]` around the texels with alpha of at least `SHOWN_ALPHA`;
/// the whole picture when none has.
fn opaque_box(rgba: &[u8], w: u32, h: u32) -> [u32; 4] {
    let (w, h) = (w as usize, h as usize);
    if w == 0 || h == 0 || rgba.len() < w * h * 4 {
        return [0, 0, w as u32, h as u32];
    }
    let shown = |x: usize, y: usize| rgba[(y * w + x) * 4 + 3] >= SHOWN_ALPHA;
    let row_shown = |y: usize| (0..w).any(|x| shown(x, y));
    let Some(top) = (0..h).find(|&y| row_shown(y)) else { return [0, 0, w as u32, h as u32] };
    let bottom = (0..h).rev().find(|&y| row_shown(y)).unwrap_or(top);
    let column_shown = |x: usize| (top..=bottom).any(|y| shown(x, y));
    let left = (0..w).find(|&x| column_shown(x)).unwrap_or(0);
    let right = (0..w).rev().find(|&x| column_shown(x)).unwrap_or(w - 1);
    [left as u32, top as u32, (right - left + 1) as u32, (bottom - top + 1) as u32]
}

#[cfg(test)]
mod visible_tests {
    use super::*;

    #[test]
    fn a_blur_thumbnail_keeps_the_color_and_the_size() {
        let (w, h) = (512u32, 288u32);
        let rgba: Vec<u8> = (0..w * h).flat_map(|_| [200u8, 100, 50, 255]).collect();
        let blur = blur_thumbnail(&rgba, w, h);
        assert_eq!(blur.len(), (BLUR_W * BLUR_H * 4) as usize);
        assert!(blur.chunks(4).all(|p| p == [200, 100, 50, 255]));
        assert!(blur_thumbnail(&rgba, 10, 10).is_empty());
        assert!(Picture::new(144, 80, vec![0; 144 * 80 * 4], None).blur.is_empty());
        assert_eq!(Picture::new(w, h, rgba, None).blur.len(), blur.len());
    }

    #[test]
    fn the_visible_box_skips_clear_bars_and_faint_edges() {
        // 8×6: clear except a 4×2 block at (2, 2), with a faint texel at
        // (0, 0).
        let mut rgba = vec![0u8; 8 * 6 * 4];
        for y in 2..4 {
            for x in 2..6 {
                rgba[(y * 8 + x) * 4 + 3] = 255;
            }
        }
        rgba[3] = 10;
        assert_eq!(opaque_box(&rgba, 8, 6), [2, 2, 4, 2]);
        // Clear on every side: a shaped icon, shown whole.
        assert_eq!(visible_box(&rgba, 8, 6), [0, 0, 8, 6]);
        // Bars above and below only: the rows between show.
        let mut wide = vec![0u8; 8 * 6 * 4];
        for y in 1..4 {
            for x in 0..8 {
                wide[(y * 8 + x) * 4 + 3] = 255;
            }
        }
        assert_eq!(visible_box(&wide, 8, 6), [0, 1, 8, 3]);
        assert_eq!(visible_box(&[0; 16], 2, 2), [0, 0, 2, 2]);
        assert_eq!(visible_box(&[255; 16], 2, 2), [0, 0, 2, 2]);
    }
}

#[derive(Clone, PartialEq, Eq, Hash, Debug)]
pub enum PictureKey {
    /// A title's icon (`icon0.png` and its stand-ins).
    Icon(String),
    /// A box art file in `art/`, which a title shows in place of its icon.
    Art(String),
    /// A title's full-screen picture: the file the user chose in
    /// `backdrops/`, or (`file` empty) `pic0.png` and its stand-ins.
    Backdrop { id: String, file: String },
    /// A picture decoded from memory with [`Host::decode`] (a Find artwork
    /// candidate): its number, and how it was decoded.
    Memory { id: u32, as_: DecodeAs },
    /// A PNG anywhere on the memory card, by its full path (`ux0:pictures/a.png`),
    /// decoded as the file it would be saved to (the title editor's Browse).
    File { path: String, as_: DecodeAs },
}

/// The cores an app can start a title with ([`Host::cores`]): the one it
/// starts with by default (the playlist's, or Emu4Vita++'s preferred one for
/// the console), and every installed core that runs the title's console,
/// the default among them.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct CoreList {
    pub app: Emulator,
    pub default: String,
    pub cores: Vec<String>,
}

/// The bytes in a game's folders in `app`, `data` and `rePatch`, from [`Host::folder_sizes`];
/// `None` where the folder does not exist.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub struct FolderSizes {
    /// `ux0:app/<id>`.
    pub app: Option<u64>,
    /// `ux0:data/<id>`.
    pub data: Option<u64>,
    /// `ux0:rePatch/<id>`.
    pub repatch: Option<u64>,
    /// `ux0:user/00/savedata/<id>`: the title's saves. Delete with data leaves them.
    pub savedata: Option<u64>,
    /// A PSP game's `.iso` image file.
    pub image: Option<u64>,
}

/// What a storage check found beside the installed games.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum LeftoverKind {
    /// `ux0:app/<id>` without an `eboot.bin`: an install that did not finish
    /// or lost its files. The system lists it and does not start it.
    EmptyApp,
    /// `ux0:patch/<id>` or `ux0:rePatch/<id>` of a title that is not installed.
    Patch,
    /// `ux0:data/<id>` of a title that is not installed. It may hold saves,
    /// so it is listed and never removed here.
    Data,
    /// `ux0:app/<id>` with an `eboot.bin` but no `sce_sys/param.sfo`: the
    /// system cannot read its name and may refuse to start it. Listed only.
    Damaged,
}

impl LeftoverKind {
    /// Whether "Remove leftovers" deletes it.
    pub fn removable(self) -> bool {
        matches!(self, LeftoverKind::EmptyApp | LeftoverKind::Patch)
    }
}

/// One finding of [`Host::storage_check`].
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Leftover {
    pub id: String,
    pub kind: LeftoverKind,
    /// The bytes in its folder(s).
    pub bytes: u64,
}

/// A `.vpk` found in `ux0:install` or a folder below it ([`Host::vpk_scan`]).
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct VpkInfo {
    /// The full path (`ux0:install/games/a.vpk`).
    pub path: String,
    /// The file's name.
    pub file: String,
    pub size: u64,
    /// Seconds since 1970; 0 when the host cannot tell.
    pub modified: u64,
    /// `TITLE`, `TITLE_ID` and `APP_VER` of the package's `sce_sys/param.sfo`.
    pub title: String,
    pub title_id: String,
    pub version: String,
    /// The version of the same title id that is installed (empty when it has none); None when it is not installed.
    pub installed: Option<String>,
    /// The package's `icon0.png`, saved as a file the host can decode.
    pub icon: Option<String>,
    /// Why the package cannot be installed ("" when it can).
    pub problem: String,
}

/// Where [`Host::vpk_install`] is, from [`Host::vpk_progress`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum VpkProgress {
    Idle,
    /// Bytes of the package's files written so far, and in all.
    Unpacking(u64, u64),
    /// The system's installer runs.
    Installing,
    /// A package comes from the network: bytes received, and in all (0 when unknown).
    Downloading(u64, u64),
}

/// One homebrew of the VitaDB list.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CatalogApp {
    /// VitaDB's own id, for the download address.
    pub id: String,
    pub name: String,
    pub title_id: String,
    pub version: String,
    /// As VitaDB writes it (`12.3 MB`).
    pub size: String,
    /// The app has data files, which are a separate download.
    pub data: bool,
    /// The version of the same title id that is installed; None when it is not.
    pub installed: Option<String>,
}

/// A folder's entry, as [`Host::list_folder`] answers it.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct FolderEntry {
    pub name: String,
    pub folder: bool,
}

/// What a running scan is reading (`installed.rs`): one step per app
/// folder, one for the database and PSM, one per PSP folder or disc image,
/// one per RetroArch playlist, one per folder of a folder category.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ScanPhase {
    Apps,
    System,
    Psm,
    Psp,
    Images,
    Retro,
    /// The folder categories' folders: one step per folder read.
    Folders,
}

impl ScanPhase {
    /// From the host's `running <done> <total> <phase>` line; Apps when unknown.
    pub fn from_key(key: &str) -> ScanPhase {
        match key {
            "system" => ScanPhase::System,
            "psm" => ScanPhase::Psm,
            "psp" => ScanPhase::Psp,
            "images" => ScanPhase::Images,
            "retro" => ScanPhase::Retro,
            "folders" => ScanPhase::Folders,
            _ => ScanPhase::Apps,
        }
    }
}

/// How a picture in memory is decoded, as the files it would be saved to.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub enum DecodeAs {
    /// Box art: fitted whole into a square with clear bars (`art/`).
    Art,
    /// Box art fitted whole into a 128 px square (a libretro box art).
    FittedArt,
    /// A backdrop (`backdrops/`).
    Backdrop,
}

/// What the editor asks the host to do to an installed game (Vita titles).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum GameWork {
    /// Remove the manual and the files of `ux0:app/<id>` that a patch in
    /// `ux0:patch/<id>` or `ux0:rePatch/<id>` replaces.
    Shrink,
    /// Uninstall the game.
    Delete,
    /// Uninstall the game and delete `ux0:data/<id>` and `ux0:rePatch/<id>`.
    DeleteWithData,
    /// Copy `ux0:user/00/savedata/<id>` to `backup/savedata/<id>` in the data
    /// folder; the answer holds the bytes copied.
    BackupSaves,
    /// Compress the game's `.iso` disc image to a `.cso` beside it, check
    /// the copy and delete the ISO; the answer holds the bytes saved.
    CompressIso,
    /// The reverse: unpack the game's `.cso` to an `.iso` beside it and delete
    /// the CSO; the answer holds the bytes the ISO takes more.
    DecompressCso,
}

pub enum Event {
    /// A scan is running, with no title list to read: steps done of the
    /// total, and the phase. Only a scan sends it; a start that reads the
    /// saved list goes straight to [`Event::Titles`].
    Scan { done: u32, total: u32, phase: ScanPhase },
    /// The titles, from the saved list or a finished scan, and how long that
    /// took. Hosts make them with [`load_catalog`] on their worker thread:
    /// with thousands of RetroArch games that is tens of milliseconds the
    /// frame loop does not spend.
    ///
    /// [`load_catalog`]: crate::library::catalog::load_catalog
    Titles(Vec<Game>, u32),
    /// A picture asked for with [`Host::request`]; `None` when there is none.
    Picture(PictureKey, Option<Picture>),
    /// A rescan the user asked for could not start (no scan thread); the
    /// titles stay as they were.
    ScanFailed,
    /// A console's libretro names asked for with [`Host::listing`]; `None`
    /// when its file is missing or empty.
    Listing(String, Option<crate::online::libretro::Listing>),
    /// The system's last-launch and install dates by title id, read from the
    /// home screen's database after [`Event::Titles`] at each start (they
    /// change with every launch, so a saved list does not keep them).
    Dates(Vec<(String, crate::library::played::SystemDates)>),
    /// [`Host::identify`] is reading a console's games: done of the total,
    /// and found so far.
    Identifying { database: String, done: u32, total: u32, found: u32 },
    /// A database's titles identified from its table, `(title id,
    /// details)`; `None` when there is no table built after the time asked
    /// for. The host has saved them to `gamedb/known.tsv` already.
    Identified(String, Option<Vec<(String, crate::online::gamedb::Details)>>),
    /// A table's titles matched to Wikidata's games ([`Host::match_wikidata`]),
    /// `(title id, game)`; `None` when the table or the labels are missing,
    /// or the table was built before the time asked for. The host has saved
    /// them to `wikidata/found.tsv` already.
    WikidataMatched(String, Option<Vec<(String, std::sync::Arc<crate::online::wikidata::Found>)>>),
    /// SELECT ▸ System ▸ Console start: the tai config and plugins after
    /// [`Host::autostart`].
    AutoStart(crate::autostart::Setup),
    /// A folder listed with [`Host::list_folder`]: its subfolders and PNG
    /// files ([`browse::sorted`](crate::shelf::browse::sorted)); `None` when it
    /// cannot be read.
    Folder(String, Option<Vec<FolderEntry>>),
    /// A title's cores in each app that can start it ([`Host::cores`]).
    Cores(String, Vec<CoreList>),
    /// [`Host::folder_sizes`] finished for this title.
    Folders(String, FolderSizes),
    /// [`Host::data_folders`] finished: the folder names.
    DataFolders(Vec<String>),
    /// [`Host::vpk_scan`] finished.
    Vpks(Vec<VpkInfo>),
    /// [`Host::vpk_install`] finished: the path, and the title id or why not.
    VpkInstalled(String, Result<String, String>),
    /// A package file was deleted from `ux0:install`: its path and whether it worked.
    VpkDeleted(String, bool),
    /// A picture came in through the web interface: the title, whether it is a
    /// backdrop (else box art) and its PNG file, which the title takes.
    WebImage { id: String, backdrop: bool, path: String },
    /// A file changed through the web interface that the library shows (a
    /// disc image): the titles' pictures and images are read again.
    WebChanged,
    /// The VitaDB list, or why it could not be fetched.
    Catalog(Result<Vec<CatalogApp>, String>),
    /// A homebrew from the list was downloaded and installed: its title id and the result.
    CatalogInstalled(String, Result<String, String>),
    /// [`Host::storage_check`] finished.
    StorageChecked(Vec<Leftover>),
    /// [`Host::storage_clean`] finished: folders removed, folders that stayed.
    StorageCleaned(u32, u32),
    /// [`Host::storage_sizes`] finished: every installed game's bytes in
    /// `ux0:app`, largest first.
    StorageSizes(Vec<(String, u64)>),
    /// [`Host::storage_shrink_all`] finished: games that lost files, bytes freed.
    StorageShrunk(u32, u64),
    /// [`Host::game_work`] finished: the bytes freed, or the reason it
    /// failed.
    GameWork(String, GameWork, Result<u64, String>),
}

/// Whether Adrenaline loads Pocket Shelf's boot plugin, which starts a PSP
/// or PS1 title with no bubble (`pspemu::plugin_state`).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PluginState {
    NoAdrenaline,
    /// Not in Adrenaline's plugin lists.
    Missing,
    /// In a list, turned off.
    Off,
    On,
}

/// A network request (`http.rs`): its id while open.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct NetId(pub i32);

/// What a request's reply becomes.
#[derive(Clone, PartialEq, Eq, Debug)]
pub enum NetKind {
    /// Text kept in memory (an API reply), with an `Authorization` header
    /// when not empty.
    Text { authorization: String },
    /// A PNG kept in memory, read with [`Host::net_bytes`].
    Bytes,
    /// A file in the data folder: a PNG, a libretro listing
    /// (`libretro/<console>.txt`, the names its page links to), or the
    /// update package.
    Save(String),
    /// A PNG fitted whole into a 128 px square, to `art/<name>.png`.
    SaveIcon(String),
}

#[derive(Clone, PartialEq, Eq, Debug)]
pub enum NetState {
    Busy { received: u64, total: u64 },
    Done { status: u16, received: u64 },
    Error(String),
}

impl NetState {
    /// From the host's `busy <received> <total>`, `done <status>
    /// <received>` or `error <reason>`.
    pub fn parse(line: &str) -> NetState {
        let mut words = line.splitn(3, ' ');
        let kind = words.next().unwrap_or("");
        let a = words.next().unwrap_or("");
        let b = words.next().unwrap_or("");
        match kind {
            "busy" => NetState::Busy { received: a.parse().unwrap_or(0), total: b.parse().unwrap_or(0) },
            "done" => NetState::Done { status: a.parse().unwrap_or(0), received: b.parse().unwrap_or(0) },
            _ => NetState::Error(line.strip_prefix("error ").unwrap_or(line).to_string()),
        }
    }
}

/// The data folder's files the app writes ([`Host::write`]), besides a
/// title's changes, `titles/<id>.json`. The Vita refuses any other path
/// (`vita/src/host.rs`): `game-info.json` was missing from its list in
/// 0.5.0, so the Game names and Game details settings reset at each start.
pub const SAVED_FILES: &[&str] = &[
    crate::library::settings::SETTINGS_FILE,
    crate::library::categories::CATEGORIES_FILE,
    crate::library::recent::RECENT_FILE,
    crate::library::overrides::CACHE_FILE,
    crate::library::settings::STATUS_BAR_FILE,
    crate::library::settings::TEXT_SIZE_FILE,
    crate::library::settings::PANEL_WIDTH_FILE,
    crate::library::settings::WEB_FILE,
    crate::library::settings::GAME_INFO_FILE,
    crate::library::settings::RETRO_VIEW_FILE,
    crate::library::settings::KEYBOARD_FILE,
    crate::library::settings::EMULATORS_FILE,
    crate::library::played::PLAYS_FILE,
    crate::library::order::SORT_FILE,
    crate::shelf::restore::LEDGER_FILE,
    crate::shelf::datadir::DATA_FOLDERS_FILE,
    crate::shelf::catalog::VITADB_CHECK_FILE,
    crate::online::steamgriddb::KEY_FILE,
    crate::updates::RECORD_FILE,
    crate::updates::UPDATE_VERSION_FILE,
    crate::autostart::AUTOSTART_FILE,
    crate::library::settings::FOLDERS_FILE,
    crate::library::settings::CORES_FILE,
    crate::autostart::RETURN_FILE,
    crate::library::categories::ROM_FOLDERS_FILE,
];

/// Whether the app writes this path of the data folder: one of
/// [`SAVED_FILES`] or a title's changes.
pub fn writable(path: &str) -> bool {
    SAVED_FILES.contains(&path) || path.strip_prefix("titles/").and_then(|name| name.strip_suffix(".json")).is_some_and(crate::library::overrides::valid_title_id)
}

pub trait Host {
    /// Microseconds since the process started.
    fn time_us(&self) -> u64;
    /// A file in the app's data folder, by a path relative to it.
    fn read(&mut self, path: &str) -> Option<Vec<u8>>;
    /// Write a file in the data folder; false when it could not be written.
    /// A host may write later, in order (the Vita writes on a worker thread:
    /// a write to the memory card took 24–30 ms of a frame); `flush` waits
    /// for every write asked for so far.
    fn write(&mut self, path: &str, data: &[u8]) -> bool;
    /// Wait until every write and delete asked for so far is done: before a
    /// launch ends the process.
    fn flush(&mut self) {}
    /// Delete a file in the data folder; true when it is gone (also when it
    /// was not there).
    fn remove(&mut self, path: &str) -> bool;
    /// The names in a folder of the data folder.
    fn list(&mut self, dir: &str) -> Vec<String>;
    fn status(&mut self) -> Status;
    /// Start listing the installed titles; answered with [`Event::Titles`].
    /// The saved list is read when there is one, unless `force` (Rescan
    /// titles), which scans and reports [`Event::Scan`] meanwhile.
    fn scan(&mut self, force: bool);
    /// Ask for a picture; answered with [`Event::Picture`].
    fn request(&mut self, key: PictureKey);
    /// Ask for a backdrop the user may go to next (a neighbor of the
    /// selection), decoded only while no [`request`](Host::request) waits;
    /// answered with [`Event::Picture`]. A host with one queue asks for it
    /// as any other picture.
    fn request_ahead(&mut self, key: PictureKey) {
        self.request(key);
    }
    /// Take back a request not yet started (an icon scrolled past); it may
    /// still be answered if decoding began.
    fn cancel(&mut self, _key: &PictureKey) {}
    /// Answers that arrived since the last call.
    fn poll(&mut self, events: &mut Vec<Event>);
    /// A line for the app's own log.
    fn log(&mut self, line: &str);
    /// Accept a launch of a listed title, sent once the frame that asked is
    /// on screen (the platform's `finish_launch`); false when refused. A
    /// game from a playlist or Emu4Vita++'s favourites starts in `with`
    /// (`EmulatorChoice::pick`); None for the rest.
    /// `core` is the title's own core in that app (`cores.json`); None
    /// starts it with its default.
    fn launch(&mut self, id: &str, with: Option<Emulator>, core: Option<&str>) -> bool;
    /// Adrenaline's boot plugin, checked before a title with no bubble
    /// starts.
    fn plugin_state(&mut self) -> PluginState;
    /// Add the plugin to Adrenaline's lists or turn it on there (the user
    /// agreed); true when it is now on.
    fn enable_plugin(&mut self) -> bool;
    /// Start a request on the host's network thread; `None` when it could
    /// not start (no network, too many open). Polled with `net_state`.
    fn net_start(&mut self, _url: &str, _kind: NetKind) -> Option<NetId> {
        None
    }
    fn net_state(&mut self, _id: NetId) -> NetState {
        NetState::Error("no network".into())
    }
    /// A finished text request's reply.
    fn net_text(&mut self, _id: NetId) -> String {
        String::new()
    }
    /// A finished `Bytes` request's reply.
    fn net_bytes(&mut self, _id: NetId) -> Vec<u8> {
        Vec::new()
    }
    /// Cancel and forget a request.
    fn net_close(&mut self, _id: NetId) {}
    /// Decode a PNG in memory; answered with [`Event::Picture`] under `key`
    /// (a [`PictureKey::Memory`]).
    fn decode(&mut self, _key: PictureKey, _png: Vec<u8>) {}
    /// Save a PNG to `art/` or `backdrops/` (fitted into a 128 px square
    /// first with `fit`), in order with the other writes.
    fn save_picture(&mut self, _path: &str, _png: Vec<u8>, _fit: bool) -> bool {
        false
    }
    /// Open the system's keyboard titled `title` over `text`, at most `max`
    /// characters, its enter button labelled Search when `search`; answered
    /// by `keyboard_answer`. False when this host has none (the desktop) or
    /// it could not open: the shelf then uses its own.
    fn keyboard_open(&mut self, _title: &str, _text: &str, _max: usize, _search: bool) -> bool {
        false
    }
    /// The system keyboard's answer: `None` while it is open, then the
    /// text typed, or `Some(None)` when it was cancelled.
    fn keyboard_answer(&mut self) -> Option<Option<String>> {
        Some(None)
    }
    /// Read `libretro/<console>.txt` and parse it with
    /// [`Listing::parse`](crate::online::libretro::Listing::parse) off the
    /// frame; answered with [`Event::Listing`] under `folder`.
    fn listing(&mut self, _folder: &str) {}
    /// Name the RetroArch games of a database (a console) from its table,
    /// `gamedb/<database>.tsv` ([`gamedb`](crate::online::gamedb)), off the
    /// frame: reading their files for a CRC can take a minute on the first
    /// run. Answered with [`Event::Identifying`] while it runs, then
    /// [`Event::Identified`]; a table built before `newer_than_ms` counts as
    /// missing and is answered at once. False when this host cannot.
    fn identify(&mut self, _database: &str, _newer_than_ms: u64) -> bool {
        false
    }
    /// Stop a running [`identify`](Host::identify); it answers with what it
    /// found so far.
    fn identify_stop(&mut self) {}
    /// Match the titles of a Wikidata table, `wikidata/<file>.tsv`
    /// ([`wikidata`](crate::online::wikidata)), to its games by name off
    /// the frame. Answered with [`Event::WikidataMatched`]; a table built
    /// before `newer_than_ms`, or missing labels, count as missing. False
    /// when this host cannot.
    fn match_wikidata(&mut self, _file: &str, _newer_than_ms: u64) -> bool {
        false
    }
    /// SELECT ▸ System ▸ Console start: read the tai config, or change it, Pocket
    /// Shelf's plugin or AutoBoot's title ([`autostart`](crate::autostart)),
    /// off the frame; answered with [`Event::AutoStart`]. False when this
    /// host cannot.
    fn autostart(&mut self, _change: crate::autostart::Change) -> bool {
        false
    }
    /// List a folder of the memory card by its full path (`ux0:`,
    /// `ux0:pictures`), off the frame: a folder can hold thousands of files.
    /// `""` lists the storage devices there are. Answered with
    /// [`Event::Folder`]. False when this host cannot.
    fn list_folder(&mut self, _dir: &str) -> bool {
        false
    }
    /// The cores a RetroArch or Emu4Vita++ game can start with, off the
    /// frame (RetroArch's cores are read from their info files); answered
    /// with [`Event::Cores`]. False when this host cannot.
    /// The folders of the folder categories ([`roms::walk`]), set before
    /// [`Host::scan`]: a scan lists their games too. With `walk`, the host
    /// reads them again now, keeping the rest of the list, and answers with
    /// [`Event::Scan`] and [`Event::Titles`] as a scan does.
    ///
    /// [`roms::walk`]: crate::library::roms::walk
    fn rom_folders(&mut self, _folders: Vec<String>, _walk: bool) {}

    /// Read again the parts of the title list these phases read (Rescan
    /// this tab), keeping the rest of the saved list; answered as a scan
    /// (`Event::Scan`, then `Event::Titles`). A host that cannot runs a
    /// full scan.
    fn rescan_some(&mut self, _phases: Vec<ScanPhase>) {
        self.scan(true);
    }

    fn cores(&mut self, _id: &str) -> bool {
        false
    }

    /// Shrink, uninstall or uninstall with its data folders one installed
    /// game, on a worker thread (a game's folder holds thousands of
    /// files); answered with [`Event::GameWork`]. False when this host
    /// cannot or is busy.
    fn game_work(&mut self, _id: &str, _work: GameWork, _data: &str) -> bool {
        false
    }

    /// Whether the game is a PSP disc image in an `.iso` file that
    /// [`GameWork::CompressIso`] can compress. A lookup in the title list,
    /// no file access.
    fn iso_compressible(&mut self, _id: &str) -> bool {
        false
    }

    /// Whether the game is a PSP disc image in a `.cso` file that
    /// [`GameWork::DecompressCso`] can unpack.
    fn cso_decompressible(&mut self, _id: &str) -> bool {
        false
    }

    /// How far a running [`GameWork::CompressIso`] has come, in percent;
    /// `None` when none runs.
    fn iso_progress(&mut self) -> Option<u8> {
        None
    }

    /// Stop a running [`GameWork::CompressIso`]; the answer is an error and
    /// the ISO stays.
    fn iso_cancel(&mut self) {}

    /// The names of the folders in `ux0:data`, on a worker thread; answered
    /// with [`Event::DataFolders`]. False when this host cannot.
    fn data_folders(&mut self) -> bool {
        false
    }

    /// The size of `ux0:data/<data>` (`<id>` when `data` is empty) and `ux0:rePatch/<id>` for one installed
    /// game, on a worker thread (a folder holds thousands of files);
    /// answered with [`Event::Folders`]. False when this host cannot.
    fn folder_sizes(&mut self, _id: &str, _data: &str) -> bool {
        false
    }

    /// List the `.vpk` files in `ux0:install` and the folders below it, with
    /// each one's name, icon and size, on a worker thread; answered with
    /// [`Event::Vpks`]. False when this host cannot.
    fn vpk_scan(&mut self) -> bool {
        false
    }

    /// Install one of those packages on a worker thread; answered with
    /// [`Event::VpkInstalled`].
    fn vpk_install(&mut self, _path: &str) -> bool {
        false
    }

    /// Fetch the VitaDB list on a worker thread; answered with [`Event::Catalog`].
    /// False when this host cannot.
    fn catalog_fetch(&mut self) -> bool {
        false
    }

    /// Download the homebrew with VitaDB id `id` and install it; answered with
    /// [`Event::CatalogInstalled`]. Progress is read with [`Host::vpk_progress`].
    fn catalog_install(&mut self, _id: &str, _title_id: &str) -> bool {
        false
    }

    /// Start (`true`) or stop the web interface. Answers its address and PIN
    /// (`192.168.1.5:8080 PIN 4821`), or `None` when it is off or cannot
    /// start (no Wi-Fi). A host without one answers `None`.
    fn web_set(&mut self, _on: bool) -> Option<String> {
        None
    }

    /// Delete a package from the install folder on a worker thread; answered with
    /// [`Event::VpkDeleted`]. False when this host cannot.
    fn vpk_delete(&mut self, _path: &str) -> bool {
        false
    }

    /// How far the install is; read each frame while it runs.
    fn vpk_progress(&mut self) -> VpkProgress {
        VpkProgress::Idle
    }

    /// The memory card's free and total bytes (`ux0:`); None when this host
    /// cannot tell. A system call, not a file read.
    fn storage_space(&mut self) -> Option<(u64, u64)> {
        None
    }

    /// Look for [`Leftover`]s on a worker thread; answered with
    /// [`Event::StorageChecked`]. False when this host cannot.
    fn storage_check(&mut self) -> bool {
        false
    }

    /// Remove the folders of these removable findings on a worker thread;
    /// answered with [`Event::StorageCleaned`]. False when it cannot start.
    fn storage_clean(&mut self, _targets: Vec<(String, LeftoverKind)>) -> bool {
        false
    }

    /// Measure every installed game's folder on a worker thread; answered
    /// with [`Event::StorageSizes`].
    fn storage_sizes(&mut self) -> bool {
        false
    }

    /// Shrink each of these games (as the editor's Shrink does) one after
    /// the other on a worker thread; answered with [`Event::StorageShrunk`].
    fn storage_shrink_all(&mut self, _ids: Vec<String>) -> bool {
        false
    }

    /// What the last title scan found, as `Label=value` pairs separated by
    /// commas (PSM, PSP and PS1, disc images, RetroArch); "" when this start
    /// read the saved list. Shown on the Diagnostics screen.
    fn scan_report(&mut self) -> String {
        String::new()
    }
    /// The Adrenaline boot plugin's last log lines, newest last.
    fn boot_log(&mut self) -> String {
        String::new()
    }

    // --- The app's own update (`updates.rs`, the Vita's `update.rs`) -------

    /// This build's version, channel and commit.
    fn build(&self) -> crate::updates::BuildInfo {
        crate::updates::BuildInfo::local()
    }
    /// Milliseconds since 1970 (the update check's record); 0 when unknown.
    fn unix_ms(&self) -> u64 {
        0
    }
    /// Whether this build can install its own update. The updater app
    /// installs and starts `POCKTSHLF` only, so a build under another title
    /// id checks but does not download.
    fn can_install_update(&self) -> bool {
        false
    }
    /// Unpack and check the downloaded package on a worker thread; false
    /// while a step runs.
    fn update_unpack(&mut self) -> bool {
        false
    }
    /// Install the updater app on a worker thread; false unless unpacked.
    fn update_install(&mut self) -> bool {
        false
    }
    /// Start the updater once this frame is shown; this process then ends.
    fn update_launch(&mut self) -> bool {
        false
    }
    /// `idle`, `busy <done> <total>`, `done <version>`, `installing`,
    /// `installed` or `error <reason>`.
    fn update_state(&mut self) -> String {
        "error unavailable".into()
    }
    /// The updater's report from its last run, read once at start: "",
    /// `ok` or `error <reason>`.
    fn update_result(&mut self) -> String {
        String::new()
    }
}
