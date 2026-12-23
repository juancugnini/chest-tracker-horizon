//! Drawing in the look of Sunset's own menu: near-black rounded cards, blue accents, and its font
//! and icons, which the game has loaded under these names (without them it falls back to its own).
use mod_api::client::hud_layout::PoseOp;
use mod_api::text::{TextContent, TextObject, TextProfile, TextStyle};
use mod_api::{ClientHost, DrawContext, GuiDraw, Text};

pub type Rect = [f32; 4];

pub const PANEL: u32 = 0xFF020202;
pub const SIDE: u32 = 0xFF0C0C0C;
pub const LINE: u32 = 0xFF2C2C2C;
pub const CARD: u32 = 0xFF121214;
pub const FIELD: u32 = 0xFF1A1A1C;
pub const HOVER: u32 = 0xFF2B2B2D;
pub const TRACK: u32 = 0xFF2A2A2A;
pub const KNOB: u32 = 0xFFB4B4BA;
pub const ACCENT: u32 = 0xFF5080FF;
pub const PICKED: u32 = 0xFF121C38;
pub const PICKED_EDGE: u32 = 0xFF3859B1;
pub const NAV: u32 = 0xFF171F34;
pub const BRIGHT: u32 = 0xFFF2F2F4;
pub const TEXT: u32 = 0xFFC4C4C8;
pub const DIM: u32 = 0xFF8A8A90;
pub const GOOD: u32 = 0xFF4ADE80;
pub const WARN: u32 = 0xFFFFAA55;

const FONT: &str = "chesttracker:sora";
const BOLD: &str = "chesttracker:sora-bold";
const ICONS: &str = "chesttracker:icons";

pub fn over(r: Rect, at: [f32; 2]) -> bool {
    at[0] >= r[0] && at[0] < r[0] + r[2] && at[1] >= r[1] && at[1] < r[1] + r[3]
}

/// The part of `r` inside `area`, if any.
pub fn inside(r: Rect, area: Rect) -> Option<Rect> {
    let (x, y) = (r[0].max(area[0]), r[1].max(area[1]));
    let (w, h) = ((r[0] + r[2]).min(area[0] + area[2]) - x, (r[1] + r[3]).min(area[1] + area[3]) - y);
    (w > 0.0 && h > 0.0).then_some([x, y, w, h])
}

pub fn styled(text: &str, bold: bool) -> Text {
    with_font(text, if bold { BOLD } else { FONT })
}

fn with_font(text: &str, font: &str) -> Text {
    let mut style = TextStyle::default();
    style.font = Some(font.to_string());
    Text::literal(text).with_style(style)
}

/// A profile the game can look up: by the id of a real account, else by name (an offline server's
/// ids are made up). It resolves only those with one of the two.
fn profile(uuid: &str, name: Option<&str>) -> TextProfile {
    let mut profile = TextProfile::default();
    let digits = uuid.replace('-', "");
    match u128::from_str_radix(&digits, 16) {
        Ok(id) if digits.len() == 32 && (name.is_none() || digits.as_bytes()[12] == b'4') => {
            profile.id = Some([(id >> 64) as u64, id as u64]);
        }
        _ => profile.name = name.filter(|n| n.len() <= 16 && n.bytes().all(|b| (0x21..=0x7E).contains(&b))).map(String::from),
    }
    profile
}

/// The rows of a rounded corner of `r`, in pixels: how far in each starts, and how much of the
/// pixel before that is covered.
fn corner(r: usize) -> Vec<(usize, f32)> {
    let radius = r as f32;
    (0..r)
        .map(|i| {
            let up = radius - (i as f32 + 0.5);
            let inset = radius - (radius * radius - up * up).sqrt();
            (inset.ceil() as usize, inset.ceil() - inset)
        })
        .collect()
}

fn faded(color: u32, by: f32) -> u32 {
    let a = ((color >> 24) as f32 * by) as u32;
    a << 24 | color & 0xFF_FFFF
}

pub struct Look<'a> {
    pub host: &'a dyn ClientHost,
    pub draw: &'a mut dyn DrawContext,
    pub mouse: [f32; 2],
    /// A screen pixel, in GUI pixels.
    px: f32,
}

impl<'a> Look<'a> {
    pub fn new(host: &'a dyn ClientHost, draw: &'a mut dyn DrawContext, mouse: [f32; 2]) -> Self {
        let px = 1.0 / host.gui_scale().unwrap_or(2).max(1) as f32;
        Self { host, draw, mouse, px }
    }

    pub fn rounded(&mut self, rect: Rect, radius: f32, color: u32) {
        let px = self.px;
        let [x, y, w, h] = rect.map(|v| (v / px).round() * px);
        let n = (radius.min(w / 2.0).min(h / 2.0) / px).floor() as usize;
        for (i, (inset, edge)) in corner(n).into_iter().enumerate() {
            let (from, to) = (x + inset as f32 * px, x + w - inset as f32 * px);
            for row in [y + i as f32 * px, y + h - (i + 1) as f32 * px] {
                self.draw.fill([from, row, to - from, px], color);
                if edge > 0.05 && inset > 0 {
                    self.draw.fill([from - px, row, px, px], faded(color, edge));
                    self.draw.fill([to, row, px, px], faded(color, edge));
                }
            }
        }
        let r = n as f32 * px;
        self.draw.fill([x, y + r, w, h - 2.0 * r], color);
    }

    pub fn bordered(&mut self, [x, y, w, h]: Rect, radius: f32, edge: u32, color: u32) {
        let px = self.px;
        self.rounded([x, y, w, h], radius, edge);
        self.rounded([x + px, y + px, w - 2.0 * px, h - 2.0 * px], radius - px, color);
    }

    /// A line one screen pixel wide.
    pub fn across(&mut self, x: f32, y: f32, w: f32) {
        self.draw.fill([x, y, w, self.px], LINE);
    }

    pub fn down(&mut self, x: f32, y: f32, h: f32) {
        self.draw.fill([x, y, self.px, h], LINE);
    }

    pub fn width(&self, text: &str, bold: bool) -> f32 {
        self.host.text_width(&styled(text, bold)).unwrap_or(0) as f32
    }

    fn put(&mut self, text: Text, at: [f32; 2], color: u32) {
        let _ = self.draw.gui_paint(&[GuiDraw::Text { text, x: at[0].round() as i32, y: at[1].round() as i32, color, shadow: false }]);
    }

    pub fn text(&mut self, text: &str, at: [f32; 2], color: u32, bold: bool) {
        if !text.is_empty() {
            self.put(styled(text, bold), at, color);
        }
    }

    pub fn icon(&mut self, icon: &str, at: [f32; 2], color: u32) {
        self.put(with_font(icon, ICONS), at, color);
    }

    /// A player's face in the middle of `rect`, about 13 wide: the game looks the skin up and
    /// shows a default one until it is there.
    pub fn head(&mut self, [x, y, w, h]: Rect, uuid: &str, name: Option<&str>) {
        // Each of its 8 texels a whole number of screen pixels.
        let size = (13.0 / 8.0 / self.px).round().max(1.0) * self.px * 8.0;
        let snap = |v: f32| (v / self.px).round() * self.px;
        let at = [snap(x + (w - size) / 2.0), snap(y + (h - size) / 2.0)];
        let object = TextObject::Player { profile: profile(uuid, name), hat: true, fallback: None };
        let _ = self.draw.gui_paint(&[
            GuiDraw::Push(vec![PoseOp::Translate(at[0], at[1]), PoseOp::Scale(size / 8.0, size / 8.0)]),
            GuiDraw::Text { text: Text::new(TextContent::Object(object)), x: 0, y: 0, color: 0xFFFFFFFF, shadow: false },
            GuiDraw::Pop,
        ]);
    }

    /// The text cut to `w`, with dots when it doesn't fit.
    pub fn fit(&self, text: &str, w: f32, bold: bool) -> String {
        if self.width(text, bold) <= w {
            return text.to_string();
        }
        let chars: Vec<char> = text.chars().collect();
        let cut = |n: usize| chars[..n].iter().collect::<String>().trim_end().to_string() + "...";
        let (mut lo, mut hi) = (0, chars.len());
        while lo < hi {
            let mid = (lo + hi).div_ceil(2);
            if self.width(&cut(mid), bold) <= w { lo = mid } else { hi = mid - 1 }
        }
        cut(lo)
    }

    /// The text in lines of at most `w`.
    pub fn wrap(&self, text: &str, w: f32) -> Vec<String> {
        let mut out = vec![String::new()];
        for word in text.split(' ') {
            let line = out.last().map_or("", String::as_str);
            let next = if line.is_empty() { word.to_string() } else { format!("{line} {word}") };
            if !line.is_empty() && self.width(&next, false) > w {
                out.push(word.to_string());
            } else if let Some(l) = out.last_mut() {
                *l = next;
            }
        }
        out
    }

    pub fn chip_width(&self, label: &str) -> f32 {
        self.width(label, false) + 15.0
    }

    pub fn chip(&mut self, rect: Rect, label: &str, picked: bool, active: bool) {
        let hot = active && over(rect, self.mouse);
        if picked {
            self.bordered(rect, 7.0, PICKED_EDGE, PICKED);
        } else {
            self.rounded(rect, 7.0, if hot { HOVER } else { FIELD });
        }
        let color = if !active { 0xFF55555A } else if picked || hot { BRIGHT } else { DIM };
        let label = self.fit(label, rect[2] - 8.0, false);
        let w = self.width(&label, false);
        self.text(&label, [rect[0] + (rect[2] - w) / 2.0, rect[1] + (rect[3] - 8.0) / 2.0], color, false);
    }

    /// A switch 19 by 10.
    pub fn switch(&mut self, [x, y]: [f32; 2], on: bool) {
        self.rounded([x, y, 19.0, 10.0], 5.0, if on { ACCENT } else { TRACK });
        let at = if on { x + 10.5 } else { x + 1.5 };
        self.rounded([at, y + 1.5, 7.0, 7.0], 3.5, if on { 0xFFFFFFFF } else { KNOB });
    }

    /// A slider 8 tall, `t` from 0 to 1.
    pub fn slider(&mut self, [x, y, w, h]: Rect, t: f32) {
        let mid = y + h / 2.0;
        let knob = x + (w - 7.0) * t.clamp(0.0, 1.0);
        self.rounded([x, mid - 1.5, w, 3.0], 1.5, TRACK);
        self.rounded([x, mid - 1.5, knob + 3.5 - x, 3.0], 1.5, ACCENT);
        self.rounded([knob, mid - 3.5, 7.0, 7.0], 3.5, 0xFFFFFFFF);
    }

    pub fn scroll_bar(&mut self, [x, y, w, h]: Rect, content: f32, scroll: f32) {
        if content > h {
            let bar = (h * h / content).max(12.0);
            self.rounded([x + w + 2.0, y + (h - bar) * scroll / (content - h), 2.0, bar], 1.0, 0xFF4A4A4E);
        }
    }

    pub fn tooltip(&mut self, lines: &[String]) {
        let lines: Vec<Text> = lines.iter().enumerate().map(|(i, l)| styled(l, i == 0 && lines.len() > 1)).collect();
        let _ = self.draw.gui_tooltip(&lines, self.mouse);
    }

    /// A tooltip with room for something `body` big under its first line; gives where that goes.
    pub fn tooltip_around(&mut self, lines: &[String], body: [f32; 2]) -> [f32; 2] {
        const PAD: f32 = 6.0;
        const LINE_H: f32 = 10.0;
        let text = lines.iter().enumerate().map(|(i, l)| self.width(l, i == 0)).fold(body[0], f32::max);
        let size = [text + 2.0 * PAD, lines.len() as f32 * LINE_H + body[1] + 2.0 * PAD + 4.0];
        let [x, y] = beside(self.mouse, size, self.draw.size());
        self.bordered([x, y, size[0], size[1]], 4.0, PICKED_EDGE, PANEL);
        let mut at = y + PAD;
        for (i, line) in lines.iter().enumerate() {
            self.text(line, [x + PAD, at], if i == 0 { BRIGHT } else { TEXT }, i == 0);
            at += LINE_H + if i == 0 { body[1] + 4.0 } else { 0.0 };
        }
        [x + PAD, y + PAD + LINE_H + 1.0]
    }

    /// A thin line between two points, `width` in screen pixels.
    pub fn stroke(&mut self, a: [f32; 2], b: [f32; 2], width: f32, color: u32) {
        let (dx, dy) = (b[0] - a[0], b[1] - a[1]);
        let len = (dx * dx + dy * dy).sqrt();
        if len > 0.01 {
            let half = width * self.px / 2.0;
            let (nx, ny) = (-dy / len * half, dx / len * half);
            self.draw.quad([[a[0] + nx, a[1] + ny], [a[0] - nx, a[1] - ny], [b[0] - nx, b[1] - ny], [b[0] + nx, b[1] + ny]], color);
        }
    }
}

/// Where a tooltip goes: right of the mouse, or left when it doesn't fit, and never off the screen.
fn beside(mouse: [f32; 2], size: [f32; 2], screen: [f32; 2]) -> [f32; 2] {
    let mut x = mouse[0] + 12.0;
    if x + size[0] > screen[0] - 4.0 {
        x = mouse[0] - 12.0 - size[0];
    }
    let fit = |v: f32, i: usize| v.min(screen[i] - size[i] - 4.0).max(4.0).round();
    [fit(x, 0), fit(mouse[1] - 12.0, 1)]
}

/// Hue (0 to 360) and saturation (0 to 1) of a colour.
pub fn hue_of(rgb: u32) -> (f64, f64) {
    let [r, g, b] = [16, 8, 0].map(|s| f64::from(rgb >> s & 0xFF) / 255.0);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let d = max - min;
    if d < 1e-9 {
        return (0.0, 0.0);
    }
    let h = if max == r { (g - b) / d } else if max == g { (b - r) / d + 2.0 } else { (r - g) / d + 4.0 };
    ((h * 60.0).rem_euclid(360.0), d / max)
}

/// The brightest colour of a hue and saturation.
pub fn from_hue(h: f64, s: f64) -> u32 {
    [5.0, 3.0, 1.0].iter().fold(0, |c, n| {
        let k = (n + h / 60.0) % 6.0;
        let v = 1.0 - s * k.min(4.0 - k).clamp(0.0, 1.0);
        c << 8 | (v * 255.0).round() as u32
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hues_come_back() {
        assert_eq!((from_hue(0.0, 1.0), from_hue(120.0, 1.0), from_hue(240.0, 1.0)), (0xFF0000, 0x00FF00, 0x0000FF));
        assert_eq!(from_hue(77.0, 0.0), 0xFFFFFF);
        for h in (0..360).step_by(5) {
            for s in [0.05, 0.3, 1.0] {
                let (h2, s2) = hue_of(from_hue(f64::from(h), s));
                assert!((h2 - f64::from(h)).abs() < 4.0 || (h2 - f64::from(h)).abs() > 356.0, "{h} {s} {h2}");
                assert!((s - s2).abs() < 0.01);
            }
        }
    }

    #[test]
    fn a_face_is_looked_up_by_one_thing() {
        let real = profile("069a79f4-44e9-4726-a5be-fca90e38aaf5", Some("Notch"));
        assert_eq!((real.id, real.name), (Some([0x069a_79f4_44e9_4726, 0xa5be_fca9_0e38_aaf5]), None));
        let offline = profile("b50ad385-829d-3141-a216-7e7d7539ba7f", Some("Notch"));
        assert_eq!((offline.id, offline.name.as_deref()), (None, Some("Notch")));
        assert_eq!(profile("x", Some("no es un nick")).name, None);
    }

    #[test]
    fn tooltips_stay_on_the_screen() {
        let screen = [400.0, 240.0];
        assert_eq!(beside([50.0, 50.0], [170.0, 100.0], screen), [62.0, 38.0]);
        assert_eq!(beside([350.0, 230.0], [170.0, 100.0], screen), [168.0, 136.0]);
        assert_eq!(beside([200.0, 5.0], [300.0, 100.0], screen), [4.0, 4.0]);
    }

    #[test]
    fn corners_are_round() {
        let c = corner(9);
        assert_eq!(c.len(), 9);
        assert!(c.windows(2).all(|w| w[0].0 >= w[1].0) && c[8].0 <= 1 && c[0].0 > 4 && c[0].0 <= 9);
        assert!(corner(0).is_empty());
    }

    #[test]
    fn what_is_scrolled_out_cannot_be_pressed() {
        let area = [0.0, 10.0, 100.0, 50.0];
        assert_eq!(inside([5.0, 5.0, 10.0, 10.0], area), Some([5.0, 10.0, 10.0, 5.0]));
        assert_eq!(inside([5.0, 60.0, 10.0, 10.0], area), None);
    }
}
