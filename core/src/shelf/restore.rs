//! The record of the games and apps this card has had, and SELECT ▸ Tools ▸
//! Export old apps / Import old apps, which write and read it as
//! `old-apps.tsv`. There is no list of them on screen: the VitaDB catalog
//! marks the missing homebrew, and the file is the way to keep or move the
//! record.
//!
//! Each scan adds what it finds to `known.tsv` in the data folder (`id`,
//! TAB, name; the file only grows, except for what the user forgets or
//! deletes in the app). The data folder is not the card's `ux0:app`, so a
//! card that was formatted or lost files keeps the record of what it held.

use std::collections::HashSet;

use super::Shelf;
use crate::host::Host;
use crate::i18n::fill;
use crate::library::categories::Platform;

pub const LEDGER_FILE: &str = "known.tsv";
/// What Export writes and Import reads, in the data folder: the same lines.
pub const EXPORT_FILE: &str = "old-apps.tsv";

/// A title the card has had.
#[derive(Clone, PartialEq, Eq, Debug)]
pub struct Seen {
    pub id: String,
    pub name: String,
}

pub fn parse(text: &str) -> Vec<Seen> {
    text.lines()
        .filter_map(|line| {
            let (id, name) = line.split_once('\t')?;
            (!id.is_empty()).then(|| Seen { id: id.to_string(), name: name.to_string() })
        })
        .collect()
}

pub fn render(list: &[Seen]) -> String {
    list.iter().map(|seen| format!("{}\t{}\n", seen.id, seen.name.replace(['\t', '\n'], " "))).collect()
}

/// Add the installed titles to the record, updating a name that changed.
/// True when the record changed.
pub fn merge<'a>(ledger: &mut Vec<Seen>, installed: impl Iterator<Item = (&'a str, &'a str)>) -> bool {
    let mut changed = false;
    for (id, name) in installed {
        match ledger.iter_mut().find(|seen| seen.id == id) {
            Some(seen) if seen.name == name => {}
            Some(seen) => {
                seen.name = name.to_string();
                changed = true;
            }
            None => {
                ledger.push(Seen { id: id.to_string(), name: name.to_string() });
                changed = true;
            }
        }
    }
    changed
}

/// Add the entries of `incoming` the record lacks, and a name where the
/// record has none. Returns (entries added, names filled in).
pub fn import(ledger: &mut Vec<Seen>, incoming: &[Seen]) -> (usize, usize) {
    let (mut added, mut named) = (0, 0);
    for seen in incoming {
        match ledger.iter_mut().find(|have| have.id == seen.id) {
            Some(have) if have.name.is_empty() && !seen.name.is_empty() => {
                have.name = seen.name.clone();
                named += 1;
            }
            Some(_) => {}
            None => {
                ledger.push(seen.clone());
                added += 1;
            }
        }
    }
    (added, named)
}

/// The record's entries that are not installed, by name.
pub fn missing<'a>(ledger: &'a [Seen], installed: &HashSet<&str>) -> Vec<&'a Seen> {
    let mut list: Vec<&Seen> = ledger.iter().filter(|seen| !installed.contains(seen.id.as_str())).collect();
    list.sort_by_key(|seen| (seen.name.to_lowercase(), seen.id.clone()));
    list
}

impl Shelf {
    /// Add what the last scan found to the record. Called after each title list.
    pub fn update_ledger(&mut self, host: &mut dyn Host) {
        let ledger = self.ledger.get_or_insert_with(|| host.read(LEDGER_FILE).map(|bytes| parse(&String::from_utf8_lossy(&bytes))).unwrap_or_default());
        let installed = self.library.games().iter().filter(|game| game.platform == Platform::Vita && !game.adrenaline).map(|game| (&*game.id, &*game.title));
        if merge(ledger, installed) {
            host.write(LEDGER_FILE, render(ledger).as_bytes());
        }
    }

    /// Take a title out of the record (deleted here on purpose).
    pub(super) fn ledger_forget(&mut self, host: &mut dyn Host, id: &str) {
        let ledger = self.ledger.get_or_insert_with(|| host.read(LEDGER_FILE).map(|bytes| parse(&String::from_utf8_lossy(&bytes))).unwrap_or_default());
        let before = ledger.len();
        ledger.retain(|seen| seen.id != id);
        if ledger.len() != before {
            host.write(LEDGER_FILE, render(ledger).as_bytes());
        }
    }

    /// The status bar's text: `12.3 GB free`, then the number of updates when VitaDB has some.
    pub(super) fn summary_text(&self) -> String {
        let t = self.t();
        let Some(free) = self.free else { return String::new() };
        let mut text = fill(t.summary_free, &[("free", &super::editor::format_size(free))]);
        if self.updates > 0 {
            text.push_str(" \u{b7} ");
            text.push_str(&fill(t.summary_updates, &[("count", &self.updates.to_string())]));
        }
        text
    }

    /// The titles in the record that are not installed: id and name. The
    /// VitaDB catalog marks them as missing homebrew.
    pub(super) fn to_reinstall(&self) -> Vec<(String, String)> {
        let installed: HashSet<&str> = self.library.games().iter().map(|game| &*game.id).collect();
        let empty = Vec::new();
        missing(self.ledger.as_ref().unwrap_or(&empty), &installed).into_iter().map(|seen| (seen.id.clone(), seen.name.clone())).collect()
    }

    /// Tools ▸ Export old apps: the whole record to `old-apps.tsv`.
    pub(super) fn export_apps(&mut self, host: &mut dyn Host) {
        self.update_ledger(host);
        let ledger = self.ledger.as_deref().unwrap_or(&[]);
        let ok = host.write(EXPORT_FILE, render(ledger).as_bytes());
        self.apps_note = if ok { format!("E{}", fill(self.t().apps_exported, &[("count", &ledger.len().to_string())])) } else { format!("E{}", self.t().apps_failed) };
    }

    /// Tools ▸ Import old apps: `old-apps.tsv` joins the record; what the
    /// record has stays, a name it lacks is filled in.
    pub(super) fn import_apps(&mut self, host: &mut dyn Host) {
        let Some(bytes) = host.read(EXPORT_FILE) else {
            self.apps_note = format!("I{}", self.t().apps_no_file);
            return;
        };
        let incoming = parse(&String::from_utf8_lossy(&bytes));
        let ledger = self.ledger.get_or_insert_with(|| host.read(LEDGER_FILE).map(|bytes| parse(&String::from_utf8_lossy(&bytes))).unwrap_or_default());
        let added = import(ledger, &incoming);
        if added.0 + added.1 > 0 {
            host.write(LEDGER_FILE, render(ledger).as_bytes());
        }
        self.apps_note = format!("I{}", fill(self.t().apps_imported, &[("count", &added.0.to_string())]));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(id: &str, name: &str) -> Seen {
        Seen { id: id.into(), name: name.into() }
    }

    #[test]
    fn the_record_round_trips_and_ignores_bad_lines() {
        let list = vec![seen("PCSB00581", "Crimsonland"), seen("VITASHELL", "VitaShell")];
        assert_eq!(parse(&render(&list)), list);
        assert_eq!(parse("no tab here\n\tno id\nA\tB\n"), vec![seen("A", "B")]);
        assert_eq!(render(&[seen("X", "a\tb\nc")]), "X\ta b c\n");
    }

    #[test]
    fn a_scan_adds_and_renames_but_never_removes() {
        let mut ledger = vec![seen("OLD000001", "Old game")];
        assert!(merge(&mut ledger, [("NEW000001", "New game"), ("OLD000001", "Old game")].into_iter()));
        assert_eq!(ledger.len(), 2);
        assert!(!merge(&mut ledger, [("NEW000001", "New game")].into_iter()));
        assert!(merge(&mut ledger, [("NEW000001", "New game 2")].into_iter()));
        assert_eq!(ledger[1].name, "New game 2");
        // An empty scan changes nothing.
        assert!(!merge(&mut ledger, std::iter::empty()));
        assert_eq!(ledger.len(), 2);
    }

    #[test]
    fn what_is_installed_again_leaves_the_list() {
        let ledger = vec![seen("B", "beta"), seen("A", "Alpha"), seen("C", "Gamma")];
        let installed: HashSet<&str> = ["B"].into_iter().collect();
        let list = missing(&ledger, &installed);
        assert_eq!(list.iter().map(|s| s.id.as_str()).collect::<Vec<_>>(), ["A", "C"]);
    }

    #[test]
    fn an_import_adds_what_is_missing_and_keeps_what_is_there() {
        let mut ledger = vec![seen("A", "Alpha"), seen("B", "")];
        let incoming = vec![seen("A", "Other name"), seen("B", "Beta"), seen("C", "Gamma"), seen("C", "Again")];
        assert_eq!(import(&mut ledger, &incoming), (1, 1));
        assert_eq!(ledger, vec![seen("A", "Alpha"), seen("B", "Beta"), seen("C", "Gamma")]);
        assert_eq!(import(&mut ledger, &incoming), (0, 0));
    }
}
