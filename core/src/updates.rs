//! The app's own updates: which build this is, the
//! releases on GitHub, which one a channel offers, and when a check at start
//! is due.

use serde_json::Value;

use crate::host::Host;
use crate::library::settings::UpdateChannel;

/// This build, compiled in by `vita/build.rs`.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct BuildInfo {
    pub version: String,
    /// "stable", "beta", "nightly" or "local".
    pub channel: String,
    pub commit: String,
    /// The number of the CI run that built it, which rises with every build;
    /// 0 for a build made by hand. An update is a release with a higher one.
    pub number: u64,
}

impl BuildInfo {
    pub fn local() -> BuildInfo {
        BuildInfo { version: "0.0.0".into(), channel: "local".into(), commit: String::new(), number: 0 }
    }

    /// The channel a fresh install checks: the one it was released on; a
    /// local build checks none.
    pub fn default_channel(&self) -> UpdateChannel {
        UpdateChannel::from_key(&self.channel).unwrap_or(UpdateChannel::Off)
    }
}

/// This fork's releases: its own builds, not the upstream's.
const REPOSITORY: &str = "ai7en/pocket-shelf-mod";
/// The newest releases, newest first.
pub fn releases_url() -> String {
    format!("https://api.github.com/repos/{REPOSITORY}/releases?per_page=10")
}
/// A release is tagged `shelf-build-<number>`, the number of its build.
const TAG_PREFIX: &str = "shelf-build-";
/// The package's name in a release, then the name builds up to 59 look for,
/// which releases still carry beside it.
const VPK_NAMES: [&str; 2] = ["retro-shelf.vpk", "pocket-shelf.vpk"];
/// Where the download goes, under the data folder; the Vita host's `http`
/// accepts only this name for a package.
pub const UPDATE_FILE: &str = "update/pocket-shelf.vpk";
/// The release's version for the updater's screen (`updater/main.c`).
pub const UPDATE_VERSION_FILE: &str = "update/version.txt";

/// A release that can be installed.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Release {
    pub tag: String,
    /// The build number in the tag.
    pub number: u64,
    pub title: String,
    /// "2026-10-05", the day it was published.
    pub date: String,
    pub url: String,
    pub size: u64,
}

/// The build number of a `shelf-build-<number>` tag.
fn tag_number(tag: &str) -> Option<u64> {
    let digits = tag.strip_prefix(TAG_PREFIX)?;
    (!digits.is_empty() && digits.len() <= 9 && digits.bytes().all(|b| b.is_ascii_digit())).then(|| digits.parse().ok()).flatten()
}

/// The installable releases of a reply to [`releases_url`]: published, with
/// the VPK attached, and tagged `shelf-build-<number>`. `None` for a reply
/// that is not the list GitHub sends.
pub fn parse_releases(text: &str) -> Option<Vec<Release>> {
    let raw: Value = serde_json::from_str(text).ok()?;
    let items = raw.as_array()?;
    let mut releases = Vec::new();
    for item in items {
        let Some(tag) = item.get("tag_name").and_then(Value::as_str) else { continue };
        let Some(number) = tag_number(tag) else { continue };
        if item.get("draft") == Some(&Value::Bool(true)) {
            continue;
        }
        let assets = item.get("assets").and_then(Value::as_array);
        let named = |name: &str| assets.and_then(|a| a.iter().find(|e| e.get("name").and_then(Value::as_str) == Some(name)));
        let Some(asset) = VPK_NAMES.into_iter().find_map(named) else { continue };
        let (Some(url), Some(size)) = (asset.get("browser_download_url").and_then(Value::as_str), asset.get("size").and_then(Value::as_f64)) else { continue };
        if !url.starts_with("https://") {
            continue;
        }
        let name = item.get("name").and_then(Value::as_str).filter(|n| !n.is_empty()).unwrap_or(tag);
        let date = item.get("published_at").and_then(Value::as_str).map(|d| d.chars().take(10).collect()).unwrap_or_default();
        releases.push(Release { tag: tag.into(), number, title: name.into(), date, url: url.into(), size: size as u64 });
    }
    Some(releases)
}

/// The newest release when its number is above the installed build's.
pub fn pick_update<'a>(releases: &'a [Release], build: &BuildInfo) -> Option<&'a Release> {
    releases.iter().max_by_key(|r| r.number).filter(|r| r.number > build.number)
}

/// A name for a release in the drawer: "build 57 (2026-11-29)".
pub fn release_label(release: &Release) -> String {
    if release.date.is_empty() {
        format!("build {}", release.number)
    } else {
        format!("build {} ({})", release.number, release.date)
    }
}

/// The installed build, in the same form: "build 57", or "local".
pub fn build_label(build: &BuildInfo) -> String {
    if build.number > 0 {
        format!("build {}", build.number)
    } else {
        build.channel.clone()
    }
}

/// The key `later` stores: the release's tag.
pub fn release_key(release: &Release) -> String {
    release.tag.clone()
}

// --- When to check -----------------------------------------------------------

/// A check at start waits this long after the last one.
pub const CHECK_INTERVAL_MS: u64 = 24 * 60 * 60 * 1000;

pub const RECORD_FILE: &str = "update.json";

/// What `update.json` keeps between starts.
#[derive(Clone, PartialEq, Eq, Debug, Default)]
pub struct UpdateRecord {
    /// When the last check finished, in ms since 1970.
    pub checked_at: u64,
    /// A release the user put off: a check at start does not offer it again.
    pub later: Option<String>,
}

impl UpdateRecord {
    pub fn load(host: &mut dyn Host) -> UpdateRecord {
        let Some(raw) = host.read(RECORD_FILE).and_then(|b| crate::library::read_json(&b).ok()) else { return UpdateRecord::default() };
        UpdateRecord {
            checked_at: raw.get("checkedAt").and_then(Value::as_f64).map_or(0, |n| n as u64),
            later: raw.get("later").and_then(Value::as_str).map(String::from),
        }
    }

    /// `JSON.stringify` of the record, as Pocket Shelf 0.1 wrote it.
    pub fn render(&self) -> String {
        let mut map = serde_json::Map::new();
        map.insert("checkedAt".into(), Value::from(self.checked_at));
        if let Some(later) = &self.later {
            map.insert("later".into(), Value::from(later.clone()));
        }
        Value::Object(map).to_string()
    }

    pub fn save(&self, host: &mut dyn Host) {
        if !host.write(RECORD_FILE, self.render().as_bytes()) {
            host.log("Update record not saved");
        }
    }
}

/// Whether a check at start is due: the last check is a day old (or the clock
/// was set back).
pub fn check_due(record: &UpdateRecord, now: u64) -> bool {
    now.saturating_sub(record.checked_at) >= CHECK_INTERVAL_MS || now < record.checked_at
}

#[cfg(test)]
mod tests {
    use super::*;

    fn release(tag: &str, extra: &str) -> String {
        let base = format!(
            r#""tag_name":"{tag}","name":"Retro Shelf {tag}","draft":false,"published_at":"2026-11-29T19:35:55Z","assets":[{{"name":"pocket-shelf.vpk","browser_download_url":"https://github.com/x/releases/download/{tag}/pocket-shelf.vpk","size":2450654}}]"#
        );
        // Later keys win in serde_json, as in a spread.
        if extra.is_empty() {
            format!("{{{base}}}")
        } else {
            format!("{{{base},{extra}}}")
        }
    }

    fn reply() -> String {
        let items = [
            release("shelf-build-57", ""),
            release("shelf-build-120", ""),
            release("shelf-build-9", ""),
            release("shelf-build-200", r#""draft":true"#),
            release("shelf-build-201", r#""assets":[]"#),
            release("shelf-nightly", ""),
            release("shelf-v0.2.0", ""),
            release("shelf-build-x1", ""),
        ];
        format!("[{}]", items.join(","))
    }

    #[test]
    fn the_retro_shelf_package_is_taken_before_the_old_name() {
        let asset = |name: &str| format!(r#"{{"name":"{name}","browser_download_url":"https://x/{name}","size":1}}"#);
        let assets = format!(r#""assets":[{},{}]"#, asset("pocket-shelf.vpk"), asset("retro-shelf.vpk"));
        let releases = parse_releases(&format!("[{}]", release("shelf-build-60", &assets))).unwrap();
        assert_eq!(releases[0].url, "https://x/retro-shelf.vpk");
    }

    fn build(number: u64) -> BuildInfo {
        BuildInfo { version: "0.6.1".into(), channel: "nightly".into(), commit: String::new(), number }
    }

    #[test]
    fn published_builds_with_the_vpk_are_kept() {
        let releases = parse_releases(&reply()).unwrap();
        let tags: Vec<&str> = releases.iter().map(|r| r.tag.as_str()).collect();
        assert_eq!(tags, ["shelf-build-57", "shelf-build-120", "shelf-build-9"]);
        assert_eq!((releases[0].number, releases[0].date.as_str(), releases[0].size), (57, "2026-11-29", 2450654));
        assert_eq!(parse_releases(r#"{"message":"API rate limit exceeded"}"#), None);
        assert_eq!(parse_releases("<html>"), None);
    }

    #[test]
    fn the_highest_number_is_offered_over_a_lower_build() {
        let releases = parse_releases(&reply()).unwrap();
        // 120 is above 57 and 9, whatever the order GitHub lists them in.
        assert_eq!(pick_update(&releases, &build(57)).map(|r| r.number), Some(120));
        assert_eq!(pick_update(&releases, &build(0)).map(|r| r.number), Some(120));
        assert_eq!(pick_update(&releases, &build(120)).map(|r| r.number), None);
        assert_eq!(pick_update(&releases, &build(500)).map(|r| r.number), None);
        assert_eq!(pick_update(&[], &build(1)).map(|r| r.number), None);
    }

    #[test]
    fn a_check_at_start_waits_a_day() {
        let now = 1_800_000_000_000;
        let at = |checked_at| UpdateRecord { checked_at, later: None };
        assert!(!check_due(&at(now - CHECK_INTERVAL_MS + 1), now));
        assert!(check_due(&at(now - CHECK_INTERVAL_MS), now));
        // A clock set back checks again.
        assert!(check_due(&at(now + 1000), now));
    }

    #[test]
    fn labels_and_the_record() {
        let releases = parse_releases(&reply()).unwrap();
        assert_eq!(release_label(&releases[1]), "build 120 (2026-11-29)");
        assert_eq!(release_key(&releases[1]), "shelf-build-120");
        assert_eq!(build_label(&build(57)), "build 57");
        assert_eq!(build_label(&BuildInfo::local()), "local");
        let record = UpdateRecord { checked_at: 1_800_000_000_000, later: Some("shelf-build-57".into()) };
        assert_eq!(record.render(), r#"{"checkedAt":1800000000000,"later":"shelf-build-57"}"#);
    }
}
