//! How the containers found are drawn in the world, as the settings say: a shape or effect, and
//! colours that are plain or flow through a palette.
use mod_api::{ClientHost, SettingSpec, WorldDepth, WorldLine, WorldQuad};

use crate::ID;

/// In the order the setting keeps them by number: new ones go last.
const SHAPES: [&str; 8] = ["full", "outline", "fill", "corners", "beam", "glow", "scan", "comet"];
const COLORS: [&str; 6] = ["plain", "rainbow", "galaxy", "fire", "ocean", "neon"];
/// How high a beam goes.
const BEAM: f64 = 48.0;
/// What one view can draw, of lines and of quads; a batch over it isn't drawn at all.
/// The trails take some of it, and some is left for other mods, who share it (SunMap's beams).
const LIMIT: usize = 4096 - 3 * crate::path::ANTS - OTHERS;
const OTHERS: usize = 900;
/// Pieces an edge is cut into for its colours to flow: as many as still fit.
const DETAIL: [usize; 4] = [8, 4, 2, 1];
/// The corners of a box in a closed walk along its edges.
const WALK: [usize; 8] = [0, 1, 3, 2, 6, 7, 5, 4];

type P3 = [f64; 3];
/// x, y, width, height.
type Rect = [f32; 4];
/// A box to draw: its corners, and whether what is searched is only inside shulkers there.
pub type Target = (P3, P3, bool);

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Style {
    shape: usize,
    colors: usize,
    loose: u32,
    nested: u32,
    width: f32,
    /// Of the faces, 0 to 1.
    opacity: f64,
    pulse: bool,
    walls: bool,
    /// Seconds, at the speed chosen.
    pub time: f64,
}

pub fn settings() -> Vec<SettingSpec> {
    let label = |k: &str| format!("{ID}.setting.{k}");
    let tip = |k: &str| format!("{ID}.setting.{k}.tooltip");
    let options = |k: &str, all: &[&str]| all.iter().map(|s| format!("{ID}.setting.{k}.{s}")).collect::<Vec<_>>();
    vec![
        SettingSpec::choice("style", label("style"), options("style", &SHAPES), 5).tooltip(tip("style")),
        SettingSpec::choice("colors", label("colors"), options("colors", &COLORS), 1).tooltip(tip("colors")),
        SettingSpec::range("effect_speed", label("effect_speed"), 0.25, 3.0, 0.25, 1.0).tooltip(tip("effect_speed")),
        SettingSpec::color("color_loose", label("color_loose"), 0x3DFF6E).tooltip(tip("color_loose")),
        SettingSpec::color("color_nested", label("color_nested"), 0xC77DFF).tooltip(tip("color_nested")),
        SettingSpec::range("line_width", label("line_width"), 1.0, 8.0, 0.5, 2.5).tooltip(tip("line_width")),
        SettingSpec::range("fill_opacity", label("fill_opacity"), 5.0, 100.0, 5.0, 25.0).tooltip(tip("fill_opacity")),
        SettingSpec::toggle("pulse", label("pulse"), true).tooltip(tip("pulse")),
        SettingSpec::toggle("through_walls", label("through_walls"), true).tooltip(tip("through_walls")),
    ]
}

fn mix(a: u32, b: u32, t: f64) -> u32 {
    [16, 8, 0].iter().fold(0, |c, s| {
        let (x, y) = (f64::from(a >> s & 0xFF), f64::from(b >> s & 0xFF));
        c | ((x + (y - x) * t).round() as u32) << s
    })
}

/// The colour at `t` of a palette that closes on itself every 1.
fn palette(colors: &[u32], t: f64) -> u32 {
    let at = t.rem_euclid(1.0) * colors.len() as f64;
    let n = at as usize % colors.len();
    mix(colors[n], colors[(n + 1) % colors.len()], at.fract())
}

fn along(a: P3, b: P3, t: f64) -> P3 {
    std::array::from_fn(|i| a[i] + (b[i] - a[i]) * t)
}

fn alpha(a: f64) -> u32 {
    ((a * 255.0) as u32).min(255) << 24
}

impl Style {
    pub fn read(host: &dyn ClientHost) -> Self {
        let speed = host.setting_f64("effect_speed").unwrap_or(1.0).clamp(0.25, 3.0);
        Self {
            shape: host.setting_choice("style").map_or(5, |n| n as usize).min(SHAPES.len() - 1),
            colors: host.setting_choice("colors").map_or(1, |n| n as usize).min(COLORS.len() - 1),
            loose: host.setting_color("color_loose").unwrap_or(0x3DFF6E),
            nested: host.setting_color("color_nested").unwrap_or(0xC77DFF),
            width: host.setting_f64("line_width").unwrap_or(2.5).clamp(1.0, 8.0) as f32,
            opacity: host.setting_f64("fill_opacity").unwrap_or(25.0).clamp(5.0, 100.0) / 100.0,
            pulse: host.setting_bool("pulse").unwrap_or(true),
            walls: host.setting_bool("through_walls").unwrap_or(true),
            // Wrapped, so it stays exact in a game open for days. All the effects repeat in it.
            time: (host.millis() % 3_600_000) as f64 / 1000.0 * speed,
        }
    }

    pub fn depth(&self) -> WorldDepth {
        if self.walls { WorldDepth::ThroughWalls } else { WorldDepth::Tested }
    }

    pub fn plain(&self, nested: bool) -> u32 {
        if nested { self.nested } else { self.loose }
    }

    /// The colour at `phase`, which moves with time: `0xRRGGBB`.
    pub fn color(&self, phase: f64, nested: bool) -> u32 {
        let t = phase - self.time * 0.25;
        match COLORS[self.colors] {
            "rainbow" => palette(&[0xFF3B3B, 0xFFB02E, 0xFFF04A, 0x3DFF6E, 0x35D6FF, 0x5A6BFF, 0xE04BFF], t),
            "galaxy" => palette(&[0x4B2BFF, 0xA13BFF, 0xFF4FD8, 0x7A5CFF, 0x2FA8FF], t),
            "fire" => palette(&[0xFF2A00, 0xFF7A00, 0xFFD23B, 0xFF9500], t),
            "ocean" => palette(&[0x0077FF, 0x00D5FF, 0x5CFFE0, 0x00A6D6], t),
            "neon" => palette(&[0xFF2BD6, 0x2BF2FF], t),
            _ => self.plain(nested),
        }
    }

    fn at(&self, p: P3, nested: bool) -> u32 {
        self.color((p[0] + p[1] + p[2]) * 0.16, nested)
    }

    /// Everything for the boxes given, the nearest first: those get the finest colours, and all
    /// of it stays within what a view can draw.
    pub fn draw(&self, boxes: &[Target]) -> (Vec<WorldLine>, Vec<WorldQuad>) {
        let (mut lines, mut quads) = (Vec::new(), Vec::new());
        // The least any box takes, kept free for the ones still to come.
        let least = {
            let (mut l, mut q) = (Vec::new(), Vec::new());
            self.shape(&([0.0; 3], [1.0; 3], false), 1, &mut l, &mut q);
            (l.len(), q.len())
        };
        for (n, b) in boxes.iter().enumerate() {
            let rest = boxes.len() - n - 1;
            for detail in DETAIL {
                let (mut l, mut q) = (Vec::new(), Vec::new());
                self.shape(b, detail, &mut l, &mut q);
                if lines.len() + l.len() + rest * least.0 <= LIMIT && quads.len() + q.len() + rest * least.1 <= LIMIT {
                    lines.append(&mut l);
                    quads.append(&mut q);
                    break;
                }
            }
        }
        (lines, quads)
    }

    /// The same effect flat, over a slot of an open container: rectangles and their colours.
    /// A beam has no place there, only its box.
    pub fn slot(&self, [x, y, w, h]: Rect, nested: bool) -> Vec<(Rect, u32)> {
        let shape = SHAPES[self.shape];
        let beat = self.beat();
        // Over the item, which has to stay in sight.
        let opacity = self.opacity.min(0.6);
        let line = (self.width / 2.0).round().clamp(1.0, 3.0);
        let mut out: Vec<(Rect, u32)> = Vec::new();
        let mut put = |r: Rect, strength: f64| {
            // Across the window, so a palette flows along a slot and from one to the next.
            let color = self.color(f64::from(r[0] + r[1]) / 90.0, nested);
            out.push((r, alpha(strength) | color));
        };
        // A frame `out` pixels outside of the slot, `thick` wide.
        let frame = |put: &mut dyn FnMut(Rect, f64), away: f32, thick: f32, strength: f64| {
            let (x, y, w, h) = (x - away, y - away, w + away * 2.0, h + away * 2.0);
            for i in 0..4 {
                let (a, b) = (w / 4.0 * i as f32, (h - thick * 2.0) / 4.0 * i as f32);
                put([x + a, y, w / 4.0, thick], strength);
                put([x + a, y + h - thick, w / 4.0, thick], strength);
                put([x, y + thick + b, thick, (h - thick * 2.0) / 4.0], strength);
                put([x + w - thick, y + thick + b, thick, (h - thick * 2.0) / 4.0], strength);
            }
        };
        let fill = |put: &mut dyn FnMut(Rect, f64), strength: f64| {
            for i in 0..4 {
                put([x, y + h / 4.0 * i as f32, w, h / 4.0], strength);
            }
        };
        match shape {
            "full" | "fill" | "beam" => fill(&mut put, opacity * beat),
            "glow" => {
                fill(&mut put, opacity * beat * 0.8);
                for (away, strength) in [(2.0, 0.55), (3.0, 0.3), (4.0, 0.12)] {
                    frame(&mut put, away, 1.0, strength * beat);
                }
            }
            "scan" => {
                fill(&mut put, opacity * 0.35);
                let (t, down) = self.sweep();
                for i in 0..3 {
                    let band = |n: i32| (y + h * (1.0 - t as f32 - down as f32 * 0.12 * n as f32)).clamp(y, y + h);
                    let (a, b) = (band(i), band(i + 1));
                    if a != b {
                        put([x, a.min(b), w, (a - b).abs()], 0.75 * (1.0 - f64::from(i) * 0.3));
                    }
                }
            }
            _ => {}
        }
        match shape {
            "fill" => {}
            "corners" => {
                let leg = (w * 0.3).round();
                for (cx, sx) in [(x - 1.0, 0.0), (x + w + 1.0, 1.0)] {
                    for (cy, sy) in [(y - 1.0, 0.0), (y + h + 1.0, 1.0)] {
                        put([cx - leg * sx, cy - line * sy, leg, line], 1.0);
                        put([cx - line * sx, cy + line - (leg + line) * sy, line, leg - line], 1.0);
                    }
                }
            }
            "comet" => {
                frame(&mut put, 1.0, 1.0, 0.35);
                // Two lights around the frame, their tails fading.
                let thick = line + 1.0;
                let (side, tall) = (w + 2.0 - thick, h + 2.0 - thick);
                let around = (side + tall) * 2.0;
                for head in [0.0, 0.5] {
                    let head = (self.time * 0.5 + head).fract() as f32 * around;
                    for i in 0..12 {
                        let s = (head - i as f32 * 2.0).rem_euclid(around);
                        let (dx, dy) = if s < side {
                            (s, 0.0)
                        } else if s < side + tall {
                            (side, s - side)
                        } else if s < side * 2.0 + tall {
                            (side * 2.0 + tall - s, tall)
                        } else {
                            (0.0, around - s)
                        };
                        put([x - 1.0 + dx, y - 1.0 + dy, thick, thick], 1.0 - f64::from(i) / 12.0);
                    }
                }
            }
            _ => frame(&mut put, 1.0, line, 1.0),
        }
        out
    }

    fn beat(&self) -> f64 {
        if self.pulse { (self.time * 2.5).sin() * 0.25 + 0.75 } else { 1.0 }
    }

    /// How high the scanner's light is, 0 to 1, and to which side its trail goes.
    fn sweep(&self) -> (f64, f64) {
        let t = (self.time * 0.5).rem_euclid(2.0);
        if t < 1.0 { (t, -1.0) } else { (2.0 - t, 1.0) }
    }

    fn shape(&self, &(lo, hi, nested): &Target, detail: usize, lines: &mut Vec<WorldLine>, quads: &mut Vec<WorldQuad>) {
        let depth = self.depth();
        // Plain colours don't change along an edge.
        let pieces = if self.colors == 0 { 1 } else { detail };
        let shape = SHAPES[self.shape];
        let beat = self.beat();
        let corner = |lo: P3, hi: P3, n: usize| -> P3 { std::array::from_fn(|i| if n >> i & 1 == 1 { hi[i] } else { lo[i] }) };
        let mut edge = |a: P3, b: P3, pieces: usize, width: f32, strength: f64| {
            for i in 0..pieces {
                let (from, to) = (along(a, b, i as f64 / pieces as f64), along(a, b, (i + 1) as f64 / pieces as f64));
                lines.push(WorldLine::new(from, to, alpha(strength) | self.at(along(from, to, 0.5), nested), width, depth));
            }
        };
        if shape != "fill" {
            let strength = if shape == "comet" { 0.35 } else { 1.0 };
            for a in 0..8 {
                for bit in [1, 2, 4] {
                    if a & bit != 0 {
                        continue;
                    }
                    let (from, to) = (corner(lo, hi, a), corner(lo, hi, a | bit));
                    if shape == "corners" {
                        edge(from, along(from, to, 0.25), 1, self.width, strength);
                        edge(along(from, to, 0.75), to, 1, self.width, strength);
                    } else {
                        edge(from, to, pieces, self.width, strength);
                    }
                }
            }
        }
        if shape == "comet" {
            // Two lights chase each other around the edges, each with a tail that fades.
            let tail = detail.max(3);
            let spot = |s: f64| {
                let s = s.rem_euclid(8.0);
                let n = s as usize % 8;
                along(corner(lo, hi, WALK[n]), corner(lo, hi, WALK[(n + 1) % 8]), s.fract())
            };
            for head in [0.0, 4.0] {
                let head = head + self.time * 2.0;
                for i in 0..tail {
                    let (a, b) = (head - i as f64 * 0.25, head - (i + 1) as f64 * 0.25);
                    // A piece that turns a corner stops at it, not to cut across the face.
                    let b = if a.floor() == b.floor() || a.fract() == 0.0 { b } else { a.floor() };
                    let fade = 1.0 - i as f64 / tail as f64;
                    edge(spot(a), spot(b), 1, self.width * (1.0 + 1.6 * fade as f32), fade);
                }
            }
        }
        let mut faces = |lo: P3, hi: P3, strength: f64| {
            for face in [[0, 1, 3, 2], [4, 5, 7, 6], [0, 1, 5, 4], [2, 3, 7, 6], [0, 2, 6, 4], [1, 3, 7, 5]] {
                let c = face.map(|n| corner(lo, hi, n));
                quads.push(WorldQuad::new(c, alpha(strength) | self.at(along(c[0], c[2], 0.5), nested), depth));
            }
        };
        match shape {
            "full" | "fill" | "beam" => faces(lo, hi, self.opacity * beat),
            // Shells that fade outwards and swell with the beat.
            "glow" => {
                for (grow, strength) in [(0.0, 0.8), (0.07, 0.4), (0.16, 0.2)] {
                    let grow = grow * (0.6 + 0.8 * beat);
                    faces(lo.map(|v| v - grow), hi.map(|v| v + grow), self.opacity * beat * strength);
                }
            }
            "scan" => faces(lo, hi, self.opacity * 0.35),
            _ => {}
        }
        if shape == "scan" {
            // A band of light that goes up and down, with a trail behind it.
            let tall = hi[1] - lo[1];
            let (t, down) = self.sweep();
            for i in 0..3 {
                let band = |n: i32| (lo[1] + tall * (t + down * 0.09 * f64::from(n))).clamp(lo[1], hi[1]);
                let (y1, y2) = (band(i), band(i + 1));
                let color = |p: P3| alpha(0.75 * (1.0 - f64::from(i) * 0.3)) | self.at(p, nested);
                for (a, b) in [([lo[0], lo[2]], [hi[0], lo[2]]), ([hi[0], lo[2]], [hi[0], hi[2]]), ([hi[0], hi[2]], [lo[0], hi[2]]), ([lo[0], hi[2]], [lo[0], lo[2]])] {
                    let c = [[a[0], y1, a[1]], [a[0], y2, a[1]], [b[0], y2, b[1]], [b[0], y1, b[1]]];
                    quads.push(WorldQuad::new(c, color(along(c[0], c[2], 0.5)), depth));
                }
            }
        }
        if shape == "beam" {
            let (x, z, y) = ((lo[0] + hi[0]) / 2.0, (lo[2] + hi[2]) / 2.0, hi[1]);
            let parts = detail.min(4);
            for i in 0..parts {
                let (y1, y2) = (y + BEAM * i as f64 / parts as f64, y + BEAM * (i + 1) as f64 / parts as f64);
                let color = alpha(0.55 * beat * (1.0 - i as f64 / (parts + 1) as f64)) | self.at([x, y1 / 6.0, z], nested);
                for (dx, dz) in [(0.12, 0.0), (0.0, 0.12)] {
                    let at = |s: f64, y: f64| [x + dx * s, y, z + dz * s];
                    quads.push(WorldQuad::new([at(-1.0, y2), at(-1.0, y1), at(1.0, y1), at(1.0, y2)], color, depth));
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn style(shape: usize, colors: usize, time: f64) -> Style {
        Style { shape, colors, loose: 0x112233, nested: 0x445566, width: 2.0, opacity: 1.0, pulse: true, walls: true, time }
    }

    #[test]
    fn everything_marked_is_drawn_within_the_limit() {
        for shape in 0..SHAPES.len() {
            for colors in 0..COLORS.len() {
                for count in [1, 7, 60, crate::SHOWN] {
                    let boxes: Vec<Target> = (0..count).map(|n| ([n as f64 * 3.0, 64.0, 0.0], [n as f64 * 3.0 + 1.0, 65.0, 1.0], n % 2 == 0)).collect();
                    let (l, q) = style(shape, colors, 1.3).draw(&boxes);
                    let what = format!("{} {} {count}: {} {}", SHAPES[shape], COLORS[colors], l.len(), q.len());
                    assert!(l.len() <= LIMIT && q.len() <= LIMIT, "{what}");
                    // The last one, the farthest, is there too.
                    let x = (count - 1) as f64 * 3.0 - 0.5;
                    assert!(l.iter().any(|l| l.from[0] > x) || q.iter().any(|q| q.corners[0][0] > x), "{what}");
                }
            }
        }
    }

    #[test]
    fn effects_stay_by_their_box_at_any_time() {
        for shape in (0..SHAPES.len()).filter(|s| SHAPES[*s] != "beam") {
            for t in 0..400 {
                let (l, q) = style(shape, 1, f64::from(t) * 0.037).draw(&[([0.0; 3], [2.0, 1.0, 1.0], false)]);
                let points = l.iter().flat_map(|l| [l.from, l.to]).chain(q.iter().flat_map(|q| q.corners));
                for p in points {
                    assert!(p[0] > -0.3 && p[0] < 2.3 && p[1] > -0.3 && p[1] < 1.3 && p[2] > -0.3 && p[2] < 1.3, "{} {p:?}", SHAPES[shape]);
                }
                // Comets run along the edges, never across a face.
                for l in &l {
                    let moved = (0..3).filter(|i| (l.from[*i] - l.to[*i]).abs() > 1e-9).count();
                    assert!(moved <= 1, "{} {l:?}", SHAPES[shape]);
                }
            }
        }
    }

    #[test]
    fn slots_are_marked_in_every_style() {
        for shape in 0..SHAPES.len() {
            for t in 0..400 {
                let marks = style(shape, 1, f64::from(t) * 0.037).slot([10.0, 20.0, 16.0, 16.0], false);
                assert!(!marks.is_empty() && marks.len() < 100);
                for (r, c) in marks {
                    let ok = r[2] > 0.0 && r[3] > 0.0 && r[0] >= 6.0 && r[1] >= 16.0 && r[0] + r[2] <= 30.01 && r[1] + r[3] <= 40.01;
                    assert!(ok && c >> 24 > 0, "{} {r:?} {c:x}", SHAPES[shape]);
                }
            }
        }
        // A beam is only its box, like the full one.
        assert_eq!(style(4, 1, 1.0).slot([0.0, 0.0, 16.0, 16.0], true), style(0, 1, 1.0).slot([0.0, 0.0, 16.0, 16.0], true));
        // To look at: each style in a row, at a few moments.
        if let Ok(to) = std::env::var("CT_SLOTS") {
            let mut s = String::new();
            for shape in 0..SHAPES.len() {
                for n in 0..5 {
                    for (r, c) in style(shape, 1, f64::from(n) * 0.45).slot([20.0 + 30.0 * n as f32, 10.0 + 26.0 * shape as f32, 16.0, 16.0], false) {
                        s += &format!("{} {} {} {} {c}\n", r[0], r[1], r[2], r[3]);
                    }
                }
            }
            std::fs::write(to, s).unwrap();
        }
    }

    #[test]
    fn colours() {
        assert_eq!(style(0, 0, 9.0).color(0.4, true), 0x445566);
        let s = style(0, 1, 0.0);
        assert_eq!(s.color(0.0, false), 0xFF3B3B);
        assert_eq!(s.color(1.0, false), s.color(0.0, false));
        assert_ne!(s.color(0.5, false), s.color(0.0, false));
        assert_eq!(mix(0x000000, 0xFF8040, 0.5), 0x804020);
    }
}
