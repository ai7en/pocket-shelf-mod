//! A tai config (`ur0:tai/config.txt`, `ux0:tai/config.txt`) read for the
//! web interface's editor: what makes a file unfit to write, and what is
//! worth a warning. Pure text functions; the tests run natively
//! (`platform-tests`).
//!
//! taiHEN reads lines of three kinds: a section (`*KERNEL`, `*main`,
//! `*NPXS10015`, `*<title id>`; `!` before a name excludes it), a plugin path
//! under the section above it, and comments (`#`). A plugin line before the
//! first section is ignored by taiHEN, which in a hand edit means the plugin
//! was pasted in the wrong place.
//!
//! - **Errors** stop a save: a file over [`MAX_BYTES`], a NUL or other control
//!   character, a section with no name, a plugin line before any section.
//! - **Warnings** are shown and do not stop a save: no `henkaku.skprx` under
//!   `*KERNEL` (taiHEN's own plugin; HENkaku does not start without it), a
//!   plugin that is not `.suprx` or `.skprx`, a `.skprx` outside `*KERNEL`, a
//!   `.suprx` under `*KERNEL`, and a kernel plugin on `ux0:` (the card is not
//!   mounted when kernel plugins load).

use std::string::String;
use std::vec::Vec;

/// The largest config written.
pub const MAX_BYTES: usize = 64 * 1024;

/// The result of looking at a config.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub errors: Vec<String>,
    pub warnings: Vec<String>,
}

/// Whether a line is a plugin path: not blank, not a comment, not a section.
fn is_plugin(line: &str) -> bool {
    let line = line.trim();
    !line.is_empty() && !line.starts_with('#') && !line.starts_with('*') && !line.starts_with('!')
}

/// Look at `text`; line numbers in the messages start at 1.
pub fn check(text: &str) -> Report {
    let mut report = Report::default();
    if text.len() > MAX_BYTES {
        report.errors.push(format!("file over {} KiB", MAX_BYTES / 1024));
        return report;
    }
    let mut section: Option<String> = None;
    let (mut kernel_henkaku, mut has_kernel) = (false, false);
    for (at, raw) in text.split('\n').enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        let number = at + 1;
        if line.chars().any(|c| c.is_control() && c != '\t') {
            report.errors.push(format!("line {number}: control character"));
            continue;
        }
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        if let Some(name) = trimmed.strip_prefix('*').or_else(|| trimmed.strip_prefix('!')) {
            if name.trim().is_empty() {
                report.errors.push(format!("line {number}: section with no name"));
            } else {
                has_kernel |= trimmed.eq_ignore_ascii_case("*KERNEL");
                section = Some(trimmed.to_string());
            }
            continue;
        }
        let Some(section) = &section else {
            report.errors.push(format!("line {number}: plugin before the first section"));
            continue;
        };
        let lower = trimmed.to_ascii_lowercase();
        let in_kernel = section.eq_ignore_ascii_case("*KERNEL");
        if in_kernel && lower.ends_with("henkaku.skprx") {
            kernel_henkaku = true;
        }
        if !(lower.ends_with(".suprx") || lower.ends_with(".skprx")) {
            report.warnings.push(format!("line {number}: {trimmed} is not a .suprx or .skprx"));
        } else if lower.ends_with(".skprx") && !in_kernel {
            report.warnings.push(format!("line {number}: kernel plugin outside *KERNEL"));
        } else if lower.ends_with(".suprx") && in_kernel {
            report.warnings.push(format!("line {number}: user plugin under *KERNEL"));
        }
        if in_kernel && lower.starts_with("ux0:") {
            report.warnings.push(format!("line {number}: kernel plugin on ux0: (not mounted when it loads)"));
        }
    }
    if !has_kernel || !kernel_henkaku {
        report.warnings.push(String::from("no henkaku.skprx under *KERNEL"));
    }
    report
}

/// The plugin lines of `text` that are on, as written: the paths.
pub fn plugins(text: &str) -> Vec<String> {
    text.split('\n').map(|line| line.strip_suffix('\r').unwrap_or(line).trim()).filter(|line| is_plugin(line)).map(String::from).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const GOOD: &str = "# taiHEN config\r\n*KERNEL\r\nur0:tai/henkaku.skprx\r\n*main\r\nur0:tai/henkaku.suprx\r\n*NPXS10015\r\nur0:tai/henkaku.suprx\r\n";

    #[test]
    fn a_standard_config_has_no_findings() {
        assert_eq!(check(GOOD), Report::default());
        assert_eq!(check("*KERNEL\nur0:tai/henkaku.skprx\n"), Report::default());
    }

    #[test]
    fn a_plugin_before_any_section_is_an_error() {
        let report = check("ur0:tai/a.suprx\n*main\n");
        assert_eq!(report.errors, vec!["line 1: plugin before the first section"]);
    }

    #[test]
    fn control_characters_and_empty_sections_are_errors() {
        assert!(!check("*KERNEL\nur0:tai/a\u{0}.skprx\n").errors.is_empty());
        assert!(!check("*\n").errors.is_empty());
        assert!(check("*KERNEL\n\tur0:tai/henkaku.skprx\t\n").errors.is_empty());
        assert!(!check(&"#".repeat(MAX_BYTES + 1)).errors.is_empty());
    }

    #[test]
    fn warnings_name_the_line() {
        let report = check("*KERNEL\nur0:tai/henkaku.skprx\nux0:tai/k.skprx\nur0:tai/u.suprx\n*main\nur0:tai/x.skprx\nur0:tai/readme.txt\n");
        assert!(report.errors.is_empty());
        assert_eq!(
            report.warnings,
            vec![
                "line 3: kernel plugin on ux0: (not mounted when it loads)",
                "line 4: user plugin under *KERNEL",
                "line 6: kernel plugin outside *KERNEL",
                "line 7: ur0:tai/readme.txt is not a .suprx or .skprx",
            ]
        );
    }

    #[test]
    fn a_config_without_henkaku_in_kernel_is_warned() {
        assert_eq!(check("*main\nur0:tai/a.suprx\n").warnings, vec!["no henkaku.skprx under *KERNEL"]);
        assert_eq!(check("").warnings, vec!["no henkaku.skprx under *KERNEL"]);
    }

    #[test]
    fn plugins_skip_comments_and_sections() {
        assert_eq!(plugins(GOOD), vec!["ur0:tai/henkaku.skprx", "ur0:tai/henkaku.suprx", "ur0:tai/henkaku.suprx"]);
    }
}
