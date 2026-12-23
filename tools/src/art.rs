//! The LiveArea layout in `vita/package/sce_sys/livearea/contents/
//! template.xml`, and a check of the pictures beside it:
//!
//!   icon0.png                         128x128  the bubble on the home screen
//!   pic0.png                          960x544  the splash the system shows
//!                                               while the app loads
//!   livearea/contents/bg.png          840x500  the LiveArea background
//!   livearea/contents/startup.png     280x158  the gate image
//!
//! `tools/pixel-art/draw.py` draws the pictures, and they are committed. The
//! Vita accepts them as indexed 8-bit PNG only.
//!
//! The pictures hold no text but the splash's name. The system draws its
//! "Start" label over the bottom of the gate image, which hid a name drawn
//! there; the name, author and version are LiveArea text instead (from
//! `vita/Cargo.toml`), in the `psmobile` style's frames as VitaShell's
//! LiveArea uses them: the name in frame2, "by <author>" in frame3,
//! "v<version>" in frame4.

use std::fs;
use std::path::Path;

use crate::manifest::{self, Manifest};

fn short_version(version: &str) -> String {
    match version.strip_suffix(".0") {
        Some(short) if short.matches('.').count() == 1 => short.to_string(),
        _ => version.to_string(),
    }
}

fn escape_xml(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// One line of LiveArea text in a frame, white with a shadow.
fn frame(id: &str, text: &str, size: u32, attributes: &str, bold: bool) -> String {
    let bold = if bold { " bold=\"on\"" } else { "" };
    format!(
        "  <frame id=\"{id}\">\n    <liveitem>\n      <text {attributes}>\n        <str color=\"#ffffff\" size=\"{size}\"{bold} shadow=\"on\">{}</str>\n      </text>\n    </liveitem>\n  </frame>\n",
        escape_xml(text)
    )
}

/// The LiveArea layout: the name large in frame2, "by <author>" under it in
/// frame3 (left out without an author), the version smaller in frame4.
fn template(manifest: &Manifest) -> String {
    let frames = [
        frame("frame2", &manifest.title, 50, r#"valign="bottom" align="left" text-align="left" text-valign="bottom" line-space="3" ellipsis="on""#, true),
        manifest
            .author
            .as_ref()
            .map(|a| frame("frame3", &format!("by {a}"), 22, r#"valign="top" align="left" text-align="left" text-valign="top" line-space="2" ellipsis="on""#, false))
            .unwrap_or_default(),
        frame("frame4", &format!("v{}", short_version(&manifest.version)), 18, r#"align="left" text-align="left" word-wrap="off" ellipsis="on""#, false),
    ];
    format!(
        "<?xml version=\"1.0\" encoding=\"utf-8\"?>\n<livearea style=\"psmobile\" format-ver=\"01.00\" content-rev=\"1\">\n  <livearea-background>\n    <image>bg.png</image>\n  </livearea-background>\n  <gate>\n    <startup-image>startup.png</startup-image>\n  </gate>\n{}</livearea>\n",
        frames.concat()
    )
}

pub fn run(root: &Path) -> Result<(), String> {
    let manifest = manifest::read(root)?;
    let file = root.join("vita/package/sce_sys/livearea/contents/template.xml");
    fs::write(&file, template(&manifest)).map_err(|e| e.to_string())?;
    println!("livearea/contents/template.xml  {}, by {}, v{}", manifest.title, manifest.author.as_deref().unwrap_or("(no author)"), short_version(&manifest.version));
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_drop_a_zero_patch() {
        assert_eq!(short_version("0.2.0"), "0.2");
        assert_eq!(short_version("0.2.1"), "0.2.1");
        assert_eq!(short_version("1.10.0"), "1.10");
    }

    /// The committed template is what the manifest gives.
    #[test]
    fn template_matches_the_committed_file() {
        let root = crate::root();
        let manifest = manifest::read(&root).unwrap();
        let committed = std::fs::read_to_string(root.join("vita/package/sce_sys/livearea/contents/template.xml")).unwrap();
        assert_eq!(template(&manifest), committed);
    }

    /// Each committed picture has the size and the form the Vita installs:
    /// 8 bits per pixel with a palette (PNG color type 3).
    #[test]
    fn committed_pictures_are_indexed_at_their_sizes() {
        let out = crate::root().join("vita/package/sce_sys");
        for (path, width, height) in [
            ("icon0.png", 128u32, 128u32),
            ("pic0.png", 960, 544),
            ("livearea/contents/bg.png", 840, 500),
            ("livearea/contents/startup.png", 280, 158),
        ] {
            let png = std::fs::read(out.join(path)).unwrap();
            assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n", "{path}");
            assert_eq!(png[16..20], width.to_be_bytes(), "{path}");
            assert_eq!(png[20..24], height.to_be_bytes(), "{path}");
            assert_eq!(png[24..26], [8, 3], "{path}");
        }
    }
}
