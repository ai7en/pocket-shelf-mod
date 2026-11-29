//! Drawers: a rounded card that slides in from the
//! right over a dimmed screen, with rows, a note and button hints. Every
//! panel uses it: the SELECT menu, the editor, the pickers and the rest.

use super::chrome::{hints, Button};
use super::tween::Tween;
use crate::gfx::{Color, Format, Gfx, Rect};
use crate::shapes::Icon;
use crate::text::Role;
use crate::theme::{Glass, Theme};
use crate::touch::Hit;
use crate::{H, W};

const MARGIN: f32 = 16.0;
const PAD_X: f32 = 24.0;
const PAD_Y: f32 = 20.0;
pub const ROW_H: f32 = 52.0;

/// The arrows an active row shows: none, a right one for a row that opens
/// something, both for a value that steps.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Step {
    None,
    Right,
    Both,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Size {
    Narrow,
    Wide,
}

/// The width setting's percent of the drawers' usual width (`PANEL_WIDTHS`
/// in the settings). A drawer has no handle on the settings, and every one
/// follows the same value, so the shelf sets it when it loads and changes it.
static WIDTH_PERCENT: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(100);

pub fn set_width_percent(percent: u32) {
    WIDTH_PERCENT.store(percent, std::sync::atomic::Ordering::Relaxed);
}

impl Size {
    pub fn width(self) -> f32 {
        let base = match self {
            Size::Narrow => 464.0,
            Size::Wide => 568.0,
        };
        let scaled = base * WIDTH_PERCENT.load(std::sync::atomic::Ordering::Relaxed) as f32 / 100.0;
        scaled.min(W - 2.0 * MARGIN)
    }
}

/// The card of a drawer or a sheet: flat in the themes of a color, glass over
/// the blurred backdrop in the glass themes. Without a backdrop on screen the
/// glass is the panel color, a little see-through.
pub fn card(gfx: &mut Gfx, theme: &Theme, card: Rect) {
    const RADIUS: f32 = 24.0;
    let white = Color::rgb(0xffffff);
    if theme.glass == Glass::None {
        gfx.round_rect(card, RADIUS, 0.0, theme.panel);
        return;
    }
    match gfx.glass_blur {
        Some(blur) => {
            // The thumbnail covers the screen: the card shows its own part.
            let t = gfx.textures.get(blur);
            let (tw, th) = (t.w as f32, t.h as f32);
            let src = Rect::new(card.x / W * tw, card.y / H * th, card.w / W * tw, card.h / H * th);
            gfx.image_rounded(blur, src, card, white, RADIUS);
        }
        None => gfx.round_rect(card, RADIUS, 0.0, theme.panel.with_a(0xe6)),
    }
    // The tint that keeps text readable over a bright backdrop.
    let tint = match theme.glass {
        Glass::Liquid => Color::rgb(0x0a1224).with_a(0x66),
        Glass::Blur => Color::rgb(0x000000).with_a(0x80),
        _ => theme.panel.with_a(0xa6),
    };
    gfx.round_rect(card, RADIUS, 0.0, tint);
    match theme.glass {
        Glass::Liquid => {
            // A bright rim, a second one inside it and a highlight along the
            // top edge, where the glass catches the light.
            gfx.round_rect(card, RADIUS, 1.5, white.with_a(0x59));
            gfx.round_rect(card.grow(-3.0), RADIUS - 3.0, 1.0, white.with_a(0x1f));
            gfx.fill(Rect::new(card.x + RADIUS, card.y + 1.5, card.w - 2.0 * RADIUS, 2.0), white.with_a(0x66));
            gfx.fill(Rect::new(card.x + RADIUS * 2.0, card.y + 3.5, card.w - 4.0 * RADIUS, 1.0), white.with_a(0x26));
        }
        Glass::Acrylic => {
            let noise = match gfx.glass_noise {
                Some(noise) => noise,
                None => {
                    let noise = gfx.add_texture(NOISE_W, NOISE_H, Format::Rgba8, grain(), false);
                    gfx.glass_noise = Some(noise);
                    noise
                }
            };
            gfx.image_rounded(noise, Rect::new(0.0, 0.0, NOISE_W as f32, NOISE_H as f32), card, white, RADIUS);
            gfx.round_rect(card, RADIUS, 1.0, theme.line.with_a(0xb0));
        }
        _ => gfx.round_rect(card, RADIUS, 1.0, white.with_a(0x2e)),
    }
}

/// Acrylic's grain: a texture stretched about 3× over the card, nearest
/// neighbor, so it reads as fine noise.
const NOISE_W: u32 = 192;
const NOISE_H: u32 = 170;

fn grain() -> Vec<u8> {
    let mut seed = 0x9e37_79b9u32;
    (0..NOISE_W * NOISE_H)
        .flat_map(|_| {
            seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let light = (seed >> 16) & 1 == 1;
            let alpha = ((seed >> 24) % 14) as u8;
            if light { [255, 255, 255, alpha] } else { [0, 0, 0, alpha] }
        })
        .collect()
}

/// Pixels per second a long value scrolls, and the pause at each end.
const MARQUEE_SPEED: f32 = 45.0;
const MARQUEE_PAUSE: f32 = 1.0;

/// How far a value of `travel` pixels beyond its room has scrolled `seconds`
/// into the run: a pause, the scroll to the end, a pause, the scroll back.
pub fn marquee_offset(seconds: f32, travel: f32) -> f32 {
    let run = travel / MARQUEE_SPEED;
    let at = seconds.rem_euclid(2.0 * (MARQUEE_PAUSE + run));
    if at < MARQUEE_PAUSE {
        0.0
    } else if at < MARQUEE_PAUSE + run {
        (at - MARQUEE_PAUSE) * MARQUEE_SPEED
    } else if at < 2.0 * MARQUEE_PAUSE + run {
        travel
    } else {
        travel - (at - 2.0 * MARQUEE_PAUSE - run) * MARQUEE_SPEED
    }
}

/// A drawer being drawn: where its content goes, top to bottom.
pub struct Drawer {
    pub theme: Theme,
    /// Left edge and width of the content.
    pub x: f32,
    pub w: f32,
    /// Where the next row goes, and the bottom of the content.
    pub y: f32,
    pub bottom: f32,
    /// The next row's index in the panel's list, for a tap: callers whose
    /// list scrolls set it to the first row shown.
    pub index: usize,
    /// Every row can be tapped (a list of files or games); otherwise only
    /// rows that open or step something (`Step::Right`, `Step::Both`).
    pub selectable: bool,
    /// Notes that wait for `hints`, which knows how many lines the hints take.
    notes: Vec<String>,
}

/// The drawer's slide: 180 ms from off screen.
pub fn slide() -> Tween {
    Tween::new(0.0, 180)
}

impl Drawer {
    /// The scrim, the card at its place along `slide` (0 off screen, 1 in),
    /// and the heading in capitals.
    pub fn open(gfx: &mut Gfx, theme: &Theme, title: &str, size: Size, slide: f32) -> Drawer {
        gfx.fill(Rect::new(0.0, 0.0, W, H), theme.scrim.alpha(slide.min(1.0)));
        // A tap on the dimmed screen goes back; one on the card does
        // nothing unless it lands on a row or a hint.
        gfx.hit(Rect::new(0.0, 0.0, W, H), Hit::Back);
        let width = size.width();
        let x = W - MARGIN - width + (1.0 - slide) * (width + MARGIN);
        let card = Rect::new(x, MARGIN, width, H - 2.0 * MARGIN);
        gfx.shadow(card, 24.0, 16.0, crate::gfx::BLACK.with_a(80));
        self::card(gfx, theme, card);
        gfx.hit(card, Hit::Block);
        let mut drawer = Drawer { theme: *theme, x: x + PAD_X, w: width - 2.0 * PAD_X, y: MARGIN + PAD_Y, bottom: H - MARGIN - PAD_Y, index: 0, selectable: false, notes: Vec::new() };
        let heading = title.to_uppercase();
        gfx.text_top(Role::Label, drawer.x + 16.0, drawer.y, theme.dim, &heading);
        drawer.y += gfx.line_height(Role::Label) + 4.0 + 4.0 + 4.0;
        drawer
    }

    /// A row (`OptionRow`): its label on the left, its value (text and/or
    /// a button symbol) on the right, and while active the arrows of `step`.
    pub fn row(&mut self, gfx: &mut Gfx, label: &str, value: Option<&str>, icon: Option<Button>, active: bool, step: Step) {
        let theme = self.theme;
        let rect = Rect::new(self.x, self.y, self.w, ROW_H);
        let index = self.index;
        self.index += 1;
        if self.selectable || step != Step::None {
            gfx.hit(rect, Hit::Row(index));
        }
        if active {
            gfx.round_rect(rect, 16.0, 0.0, theme.text.with_a(0x1c));
        }
        let role = if active { Role::BodyBold } else { Role::Body };
        let baseline = (rect.y + ROW_H / 2.0 - gfx.line_height(role) / 2.0 + gfx.ascent(role)).round();
        let label_end = gfx.text(role, rect.x + 16.0, baseline, if active { theme.text } else { theme.dim }, label);
        // Right to left: arrow, icon, value, left arrow.
        let mut right = rect.right() - 16.0;
        if active && step != Step::None {
            right -= 16.0;
            gfx.icon(Icon::ArrowRight, right, rect.y + 10.0, theme.dim);
            if step == Step::Both {
                // A finger-wide place around the small arrow.
                gfx.hit(Rect::new(right - 16.0, rect.y, 48.0, ROW_H), Hit::Arrow(index, 1));
            }
            right -= 8.0;
        }
        if let Some(icon) = icon {
            right -= 32.0;
            icon.draw(gfx, right, rect.y + 10.0);
            right -= 8.0;
        }
        if let Some(value) = value {
            let base = (rect.y + ROW_H / 2.0 - gfx.line_height(Role::BodyBold) / 2.0 + gfx.ascent(Role::BodyBold)).round();
            // A value longer than the room beside the label (a translation,
            // a large text size) is cut, never drawn over the label.
            let arrow = if active && step == Step::Both { 24.0 } else { 0.0 };
            let room = right - label_end - 16.0 - arrow;
            let full = gfx.measure(Role::BodyBold, value);
            let color = if active { theme.accent } else { theme.dim };
            if active && full > room && room > 32.0 {
                // The selected row's long value scrolls through its room.
                let left = right - room;
                let offset = marquee_offset(gfx.now_ms as f32 / 1000.0, full - room);
                gfx.clip(Some(Rect::new(left, rect.y, room, ROW_H)));
                gfx.text(Role::BodyBold, left - offset, base, color, value);
                gfx.clip(None);
                right -= room + 8.0;
            } else {
                let value = gfx.fit(Role::BodyBold, value, room);
                let width = gfx.measure(Role::BodyBold, &value);
                gfx.text(Role::BodyBold, right - width, base, color, &value);
                right -= width + 8.0;
            }
        }
        if active && step == Step::Both {
            gfx.icon(Icon::ArrowLeft, right - 16.0, rect.y + 10.0, theme.dim);
            gfx.hit(Rect::new(right - 32.0, rect.y, 48.0, ROW_H), Hit::Arrow(index, -1));
        }
        self.y += ROW_H + 4.0;
    }

    /// Dim text, broken into lines, from the current row down.
    pub fn text(&mut self, gfx: &mut Gfx, text: &str) {
        let line_h = gfx.line_height(Role::Small);
        for line in gfx.wrap(Role::Small, text, self.w) {
            gfx.text_top(Role::Small, self.x, self.y, self.theme.dim, &line);
            self.y += line_h + 4.0;
        }
    }

    /// Leave `h` pixels of room from the current row down; returns its top.
    pub fn space(&mut self, h: f32) -> f32 {
        let top = self.y;
        self.y += h;
        top
    }

    /// Dim text, broken into lines, at the bottom above the hints. With
    /// `hint_lines` above 0 the drawing waits for `hints`, so that the note
    /// clears however many lines the hints wrap to; a second note stands
    /// above the first. With 0 there are no hints and it is drawn at once.
    pub fn note(&mut self, gfx: &mut Gfx, text: &str, hint_lines: usize) {
        if hint_lines > 0 {
            self.notes.push(text.to_string());
        } else {
            self.draw_note(gfx, text, self.bottom);
        }
    }

    /// The height a note of `text` takes.
    pub fn note_height(&self, gfx: &mut Gfx, text: &str) -> f32 {
        gfx.wrap(Role::Small, text, self.w).len() as f32 * (gfx.line_height(Role::Small) + 4.0)
    }

    /// How many rows fit above a note of `text` (at least 1), from the
    /// current row down.
    pub fn rows_above_note(&self, gfx: &mut Gfx, text: &str) -> usize {
        let room = self.bottom - self.note_height(gfx, text) - self.y;
        (room / (ROW_H + 4.0)).floor().max(1.0) as usize
    }

    /// Draw `text` ending at `bottom`; the top of what it drew.
    fn draw_note(&mut self, gfx: &mut Gfx, text: &str, bottom: f32) -> f32 {
        let lines = gfx.wrap(Role::Small, text, self.w);
        let line_h = gfx.line_height(Role::Small);
        let mut y = bottom - lines.len() as f32 * (line_h + 4.0);
        let top = y;
        // Whatever stands under the note (a row a long note reaches) is covered
        // rather than drawn through.
        let backing = if self.theme.glass == Glass::None { self.theme.panel } else { self.theme.panel.with_a(0xd9) };
        gfx.fill(Rect::new(self.x - 8.0, top - 4.0, self.w + 16.0, bottom - top + 8.0), backing);
        for line in &lines {
            gfx.text_top(Role::Small, self.x, y, self.theme.dim, line);
            y += line_h + 4.0;
        }
        top
    }

    /// The lines `hints` will use: hints that do not fit the width go to the
    /// next line, since a translated label is longer than the English one.
    pub fn hint_lines(&self, gfx: &mut Gfx, items: &[(Button, &str)]) -> usize {
        super::chrome::wrap_hints(gfx, items, self.w).len().max(1)
    }

    /// Button hints at the bottom, wrapped to the drawer's width, the last line on the drawer's last line.
    pub fn hints(&mut self, gfx: &mut Gfx, items: &[(Button, &str)]) {
        let theme = self.theme;
        let lines = super::chrome::wrap_hints(gfx, items, self.w);
        let count = lines.len();
        for (n, range) in lines.into_iter().enumerate() {
            hints(gfx, &theme, &items[range], self.x, self.bottom - 16.0 - (count - 1 - n) as f32 * 40.0);
        }
        // The notes go above the hints, the last one nearest.
        let mut bottom = self.bottom - (count - 1) as f32 * 40.0 - 36.0;
        for text in std::mem::take(&mut self.notes).iter().rev() {
            bottom = self.draw_note(gfx, text, bottom);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_long_value_pauses_scrolls_to_its_end_and_back() {
        let travel = 90.0;
        assert_eq!(marquee_offset(0.0, travel), 0.0);
        assert_eq!(marquee_offset(MARQUEE_PAUSE * 0.5, travel), 0.0);
        let mid = marquee_offset(MARQUEE_PAUSE + 1.0, travel);
        assert!((mid - MARQUEE_SPEED).abs() < 0.01, "{mid}");
        assert_eq!(marquee_offset(MARQUEE_PAUSE + travel / MARQUEE_SPEED + 0.5, travel), travel);
        // A full cycle later it is at the start again.
        let cycle = 2.0 * (MARQUEE_PAUSE + travel / MARQUEE_SPEED);
        assert!(marquee_offset(cycle, travel).abs() < 0.01);
        for tenth in 0..400 {
            let offset = marquee_offset(tenth as f32 / 10.0, travel);
            assert!((0.0..=travel).contains(&offset), "{offset}");
        }
    }
}
