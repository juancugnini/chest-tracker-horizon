//! A trail of ants from the player to the containers found: a way that can be walked, looked for
//! a little each tick so the game doesn't stutter, and drawn on the ground.
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

use mod_api::{BlockState, ClientHost, LevelRef, SettingSpec, WorldLine, WorldQuad};

use crate::bank::Pos;
use crate::style::Style;
use crate::{ID, center, distance};

/// Time a tick may spend looking for a way: the first one, and again for one already shown.
const SEARCH_MS: [u64; 2] = [8, 2];
/// Places a search looks at before it settles for the nearest it got.
/// Enough for the Nether's roof as far as it is loaded, to find the hole in it.
const PLACES: usize = 120_000;
/// How high the player gets on foot, how far down is walked without a thought, and how far down
/// is looked for ground at all.
const JUMP: f64 = 1.25;
const DROP: f64 = 3.0;
const DEEP: i32 = 320;
/// Ants drawn at once, and how far apart they go. An ant takes three quads and three lines.
pub const ANTS: usize = 160;
const APART: f64 = 0.6;
/// Nothing is drawn nearer to the eye than this: a line there stretches across the screen. The
/// ground under someone standing is farther.
const CLEAR: f64 = 1.4;

type P3 = [f64; 3];

pub fn settings() -> Vec<SettingSpec> {
    let label = |k: &str| format!("{ID}.setting.{k}");
    let tip = |k: &str| format!("{ID}.setting.{k}.tooltip");
    vec![
        SettingSpec::toggle("path", label("path"), false).tooltip(tip("path")),
        SettingSpec::range("path_count", label("path_count"), 1.0, 5.0, 1.0, 1.0).tooltip(tip("path_count")),
        SettingSpec::choice("path_style", label("path_style"), [label("path_style.ants"), label("path_style.dashes")], 0).tooltip(tip("path_style")),
    ]
}

/// What a block is to someone walking.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Cell {
    Open,
    /// Something to bump into or stand on, this high.
    Floor(f64),
    /// Water or a ladder: up and down it goes.
    Climb,
    /// Lava, or not loaded.
    Never,
}

impl Cell {
    fn free(self) -> bool {
        matches!(self, Cell::Open | Cell::Climb)
    }
}

pub trait Ground {
    fn cell(&mut self, p: Pos) -> Cell;
}

/// The level's blocks, each state worked out once.
struct World<'a> {
    host: &'a dyn ClientHost,
    level: LevelRef,
    known: &'a mut HashMap<BlockState, Cell>,
}

impl Ground for World<'_> {
    fn cell(&mut self, p: Pos) -> Cell {
        let Some(state) = self.level.block_state(self.host, p) else { return Cell::Never };
        if let Some(c) = self.known.get(&state) {
            return *c;
        }
        let Some(id) = crate::world::block_id(self.host, self.level, p) else { return Cell::Never };
        let cell = kind(&id, &self.host.block_collision(p));
        self.known.insert(state, cell);
        cell
    }
}

/// What a block with this name and these collision boxes is.
fn kind(id: &str, boxes: &[[f64; 6]]) -> Cell {
    let top = boxes.iter().map(|b| b[4]).fold(0.0, f64::max);
    let name = id.strip_prefix("minecraft:").unwrap_or(id);
    match name {
        "lava" | "fire" | "soul_fire" | "campfire" | "soul_campfire" | "cactus" | "sweet_berry_bush" | "powder_snow" => Cell::Never,
        "water" | "bubble_column" | "kelp" | "kelp_plant" | "seagrass" | "tall_seagrass" | "ladder" | "scaffolding" | "vine" => Cell::Climb,
        n if n.contains("_vines") => Cell::Climb,
        // Opened by hand on the way.
        n if n != "iron_door" && (n.ends_with("_door") || n.ends_with("_fence_gate")) => Cell::Open,
        // An open one stands against a side and leaves the hole free.
        n if n.ends_with("trapdoor") && boxes.iter().all(|b| b[3] - b[0] < 0.5 || b[5] - b[2] < 0.5) => Cell::Open,
        _ if top > 0.0 => Cell::Floor(top),
        _ => Cell::Open,
    }
}

/// How high the feet are for someone at `p`, if they can be there.
fn stand(g: &mut impl Ground, p: Pos) -> Option<f64> {
    let y = f64::from(p[1]);
    let up = |n: i32| [p[0], p[1] + n, p[2]];
    let feet = match g.cell(p) {
        Cell::Climb => y,
        // A slab, a carpet, snow.
        Cell::Floor(h) if h <= 0.5 => {
            if h > 0.2 && !g.cell(up(2)).free() {
                return None;
            }
            y + h
        }
        Cell::Open => match g.cell(up(-1)) {
            Cell::Floor(h) if h > 0.5 => y - 1.0 + h,
            Cell::Climb => y,
            _ => return None,
        },
        _ => return None,
    };
    g.cell(up(1)).free().then_some(feet)
}

#[derive(PartialEq)]
struct Next {
    cost: f64,
    at: Pos,
}
impl Eq for Next {}
impl Ord for Next {
    fn cmp(&self, o: &Self) -> Ordering {
        o.cost.total_cmp(&self.cost).then_with(|| self.at.cmp(&o.at))
    }
}
impl PartialOrd for Next {
    fn partial_cmp(&self, o: &Self) -> Option<Ordering> {
        Some(self.cmp(o))
    }
}

/// A place reached.
struct Reached {
    from: Pos,
    cost: f64,
    feet: f64,
    done: bool,
}

pub struct Search {
    blocks: Vec<Pos>,
    goal: P3,
    open: BinaryHeap<Next>,
    reached: HashMap<Pos, Reached>,
    /// The place nearest to the goal so far.
    best: Option<(f64, Pos)>,
    looked: usize,
    since: u64,
}

impl Search {
    /// `blocks` are the container's.
    fn new(g: &mut impl Ground, from: P3, blocks: Vec<Pos>) -> Self {
        let goal = center(blocks[0], &blocks[1..]);
        let mut s = Self { blocks, goal, open: BinaryHeap::new(), reached: HashMap::new(), best: None, looked: 0, since: 0 };
        let at: Pos = [from[0].floor() as i32, (from[1] + 0.01).floor() as i32, from[2].floor() as i32];
        // On an edge the feet are over the next block; in the air, over the ground below.
        let around = [[0, 0], [1, 0], [-1, 0], [0, 1], [0, -1], [1, 1], [1, -1], [-1, 1], [-1, -1]];
        let near = [0, 1, -1].into_iter().flat_map(|dy| around.map(|[dx, dz]| [at[0] + dx, at[1] + dy, at[2] + dz]));
        let below = (2..64).map(|dy| [at[0], at[1] - dy, at[2]]);
        for p in near.chain(below) {
            if let Some(feet) = stand(g, p) {
                s.reached.insert(p, Reached { from: p, cost: 0.0, feet, done: false });
                s.open.push(Next { cost: s.left(p), at: p });
                break;
            }
        }
        s
    }

    fn left(&self, p: Pos) -> f64 {
        distance([f64::from(p[0]) + 0.5, f64::from(p[1]) + 0.5, f64::from(p[2]) + 0.5], self.goal)
    }

    /// Whether the container is at hand from `p`.
    fn arrived(&self, p: Pos) -> bool {
        self.blocks.iter().any(|b| {
            let (side, up) = ((b[0] - p[0]).abs() + (b[2] - p[2]).abs(), b[1] - p[1]);
            side == 1 && (-1..=2).contains(&up) || side == 0 && (up == -1 || up == 2)
        })
    }

    fn reach(&mut self, from: Pos, at: Pos, feet: f64, step: f64) {
        let cost = self.reached[&from].cost + step;
        if self.reached.get(&at).is_none_or(|r| !r.done && cost < r.cost - 1e-9) {
            self.reached.insert(at, Reached { from, cost, feet, done: false });
            // Leaning to the goal: a good way soon and not the best one late.
            self.open.push(Next { cost: cost + self.left(at) * 1.2, at });
        }
    }

    /// Goes on until `stop` says so. The way, and whether it gets there, once there is an answer.
    fn run(&mut self, g: &mut impl Ground, mut stop: impl FnMut() -> bool) -> Option<(Vec<P3>, bool)> {
        while let Some(Next { at, .. }) = self.open.pop() {
            let r = self.reached.get_mut(&at)?;
            if std::mem::replace(&mut r.done, true) {
                continue;
            }
            let feet = r.feet;
            let left = self.left(at);
            if self.best.is_none_or(|b| left < b.0) {
                self.best = Some((left, at));
            }
            if self.arrived(at) {
                return Some((self.way(at), true));
            }
            self.looked += 1;
            if self.looked >= PLACES {
                break;
            }
            self.steps(g, at, feet);
            if self.looked.is_multiple_of(32) && stop() {
                return None;
            }
        }
        Some((self.best.map(|b| self.way(b.1)).unwrap_or_default(), false))
    }

    fn steps(&mut self, g: &mut impl Ground, at: Pos, feet: f64) {
        let to = |dx: i32, dy: i32, dz: i32| [at[0] + dx, at[1] + dy, at[2] + dz];
        for (dx, dz) in [(1, 0), (-1, 0), (0, 1), (0, -1)] {
            for dy in (-DEEP..=1).rev() {
                let p = to(dx, dy, dz);
                let Some(y) = stand(g, p) else {
                    // Down only through what is open.
                    if dy <= 0 && !(g.cell(p).free() && g.cell(to(dx, dy + 1, dz)).free()) {
                        break;
                    }
                    continue;
                };
                let rise = y - feet;
                // Room for the head while going up, or over the edge while going down.
                if rise <= JUMP && (dy < 1 || g.cell(to(0, 2, 0)).free()) && (dy >= 0 || g.cell(to(dx, 1, dz)).free()) {
                    // A long fall costs more than a ladder as long, and is taken when there is no
                    // gentler way near. Water breaks it.
                    let extra = match g.cell(p) {
                        Cell::Climb => 1.0,
                        _ if -rise > 20.0 => 30.0 - rise,
                        _ if -rise > DROP => 10.0 - rise,
                        _ => 0.0,
                    };
                    self.reach(at, p, y, 1.0 + rise.abs() * 0.5 + extra);
                }
                break;
            }
        }
        for (dx, dz) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
            let clear = [(dx, 0), (0, dz)].into_iter().all(|(x, z)| g.cell(to(x, 0, z)).free() && g.cell(to(x, 1, z)).free());
            if clear && let Some(y) = stand(g, to(dx, 0, dz)).filter(|y| (y - feet).abs() < 0.6) {
                self.reach(at, to(dx, 0, dz), y, 1.42);
            }
        }
        for dy in [1, -1] {
            let p = to(0, dy, 0);
            if (g.cell(at) == Cell::Climb || dy < 0 && g.cell(p) == Cell::Climb)
                && let Some(y) = stand(g, p)
            {
                self.reach(at, p, y, 1.5);
            }
        }
    }

    /// From the start to `end` along the ground, going up and down at the blocks' edges.
    fn way(&self, end: Pos) -> Vec<P3> {
        let spot = |p: Pos| [f64::from(p[0]) + 0.5, self.reached[&p].feet, f64::from(p[2]) + 0.5];
        let mut back = vec![end];
        let mut at = end;
        while self.reached[&at].from != at {
            at = self.reached[&at].from;
            back.push(at);
        }
        let mut out: Vec<P3> = Vec::new();
        for p in back.into_iter().rev().map(spot) {
            if let Some(last) = out.last().copied()
                && (last[1] - p[1]).abs() > 0.01
                && (last[0] != p[0] || last[2] != p[2])
            {
                // Down a hole by its middle.
                let (x, z) = if last[1] - p[1] > 1.5 { (p[0], p[2]) } else { ((last[0] + p[0]) / 2.0, (last[2] + p[2]) / 2.0) };
                out.extend([[x, last[1], z], [x, p[1], z]]);
            }
            out.push(p);
        }
        out
    }
}

struct Trail {
    to: Pos,
    points: Vec<P3>,
    /// When it was found, and when it is looked for again.
    made: u64,
    until: u64,
}

#[derive(Default)]
pub struct Trails {
    trails: Vec<Trail>,
    search: Option<(Pos, Search)>,
    known: HashMap<BlockState, Cell>,
}

/// The nearest point of a way to `p`: its segment, the point, and how far it is.
fn nearest(points: &[P3], p: P3) -> Option<(usize, P3, f64)> {
    let mut best: Option<(usize, P3, f64)> = None;
    for (i, w) in points.windows(2).enumerate() {
        let d: P3 = std::array::from_fn(|k| w[1][k] - w[0][k]);
        let len = d.iter().map(|v| v * v).sum::<f64>();
        let t = if len < 1e-9 { 0.0 } else { ((0..3).map(|k| (p[k] - w[0][k]) * d[k]).sum::<f64>() / len).clamp(0.0, 1.0) };
        let q = std::array::from_fn(|k| w[0][k] + d[k] * t);
        let far = distance(p, q);
        // The last of the equals: a way that comes back by here is cut short.
        if best.is_none_or(|b| far <= b.2) {
            best = Some((i, q, far));
        }
    }
    best
}

/// How far the player is from the nearest point of a way. Flying over it is not straying.
fn strayed(from: P3, q: P3, far: f64) -> f64 {
    if from[1] > q[1] { distance([from[0], q[1], from[2]], q) } else { far }
}

/// What is left of a way: from the feet, or from the way itself for someone in the air.
fn shown(points: &[P3], from: P3) -> Vec<P3> {
    let Some((i, q, _)) = nearest(points, from) else { return Vec::new() };
    let mut out = if (from[1] - q[1]).abs() < JUMP { vec![from, q] } else { vec![q] };
    out.extend(&points[i + 1..]);
    out
}

impl Trails {
    pub fn clear(&mut self) {
        self.trails.clear();
        self.search = None;
    }

    /// Keeps a way to each of `targets` (a container's blocks), a little at a time.
    pub fn step(&mut self, host: &dyn ClientHost, level: LevelRef, from: P3, now: u64, targets: &[Vec<Pos>]) {
        let wanted = |to: &Pos| targets.iter().any(|t| t[0] == *to);
        self.trails.retain(|t| wanted(&t.to));
        if self.search.as_ref().is_some_and(|s| !wanted(&s.0)) {
            self.search = None;
        }
        let mut ground = World { host, level, known: &mut self.known };
        if self.search.is_none() {
            let trails = &self.trails;
            let next = targets.iter().find(|t| {
                trails.iter().find(|tr| tr.to == t[0]).is_none_or(|tr| {
                    let off = nearest(&tr.points, from).map_or(f64::INFINITY, |(_, q, far)| strayed(from, q, far));
                    // Strayed from it, or the blocks may have changed. Not at every tick either way.
                    now > tr.until || off > 3.0 && now > tr.made + 500
                })
            });
            self.search = next.map(|t| (t[0], Search { since: now, ..Search::new(&mut ground, from, t.clone()) }));
        }
        let Some((to, search)) = &mut self.search else { return };
        let shown = self.trails.iter().any(|t| t.to == *to);
        let end = host.millis() + SEARCH_MS[usize::from(shown)];
        let Some((mut points, there)) = search.run(&mut ground, || host.millis() >= end) else { return };
        let to = *to;
        if !there {
            // As far as it is known; from there on, straight.
            points.push(search.goal);
        }
        if points.len() < 2 {
            points.insert(0, from);
        }
        // What took long to find is looked for less often.
        let took = now - search.since;
        let until = now + if there { 4000 } else { 8000 } + took * 4;
        self.search = None;
        self.trails.retain(|t| t.to != to);
        self.trails.push(Trail { to, points, made: now, until });
    }

    /// The containers trails lead to now, so the nearest one doesn't change at every step.
    pub fn leads_to(&self, to: Pos) -> bool {
        self.trails.iter().any(|t| t.to == to)
    }

    /// Seen from `eye`, for a player with the feet at `from`.
    pub fn draw(&self, from: P3, eye: P3, style: &Style, dashes: bool) -> (Vec<WorldLine>, Vec<WorldQuad>) {
        let (mut lines, mut quads) = (Vec::new(), Vec::new());
        let each = ANTS / self.trails.len().max(1);
        for t in &self.trails {
            for (at, dir) in ants(&shown(&t.points, from), style.time * 1.3, each) {
                if distance(at, eye) < CLEAR {
                    continue;
                }
                ant(at, dir, style, dashes, &mut lines, &mut quads);
            }
        }
        (lines, quads)
    }
}

/// Where the ants are and where they go, the nearest first. They are counted from the end, so
/// they keep their pace whatever the player does at the start.
fn ants(points: &[P3], walked: f64, most: usize) -> Vec<(P3, P3)> {
    let total: f64 = points.windows(2).map(|w| distance(w[0], w[1])).sum();
    let mut next = (total + walked).rem_euclid(APART);
    let mut before = 0.0;
    let mut out = Vec::new();
    for w in points.windows(2) {
        let len = distance(w[0], w[1]);
        while next < before + len && len > 1e-6 {
            if out.len() >= most {
                return out;
            }
            let dir: P3 = std::array::from_fn(|k| (w[1][k] - w[0][k]) / len);
            out.push((std::array::from_fn(|k| w[0][k] + dir[k] * (next - before)), dir));
            next += APART;
        }
        before += len;
    }
    out
}

fn ant(at: P3, dir: P3, style: &Style, dashes: bool, lines: &mut Vec<WorldLine>, quads: &mut Vec<WorldQuad>) {
    let flat = (dir[0] * dir[0] + dir[2] * dir[2]).sqrt();
    let side = if flat > 1e-3 { [-dir[2] / flat, 0.0, dir[0] / flat] } else { [1.0, 0.0, 0.0] };
    // `a` along the way, `b` to its side, a little over the ground.
    let spot = |a: f64, b: f64| -> P3 { [at[0] + dir[0] * a + side[0] * b, at[1] + 0.05 + dir[1] * a, at[2] + dir[2] * a + side[2] * b] };
    let color = 0xFF00_0000 | style.color((at[0] + at[1] + at[2]) * 0.16, false);
    let depth = style.depth();
    if dashes {
        quads.push(WorldQuad::new([spot(-0.17, -0.05), spot(0.17, -0.05), spot(0.17, 0.05), spot(-0.17, 0.05)], color, depth));
        return;
    }
    for (o, a, b) in [(-0.12, 0.09, 0.065), (0.0, 0.05, 0.035), (0.095, 0.055, 0.05)] {
        quads.push(WorldQuad::new([spot(o - a, 0.0), spot(o, -b), spot(o + a, 0.0), spot(o, b)], color, depth));
    }
    for (i, o) in [-0.035, 0.0, 0.035].into_iter().enumerate() {
        let swing = (style.time * 14.0 + i as f64 * 2.1).sin() * 0.03;
        lines.push(WorldLine::new(spot(o * 1.6 + swing, -0.11), spot(o * 1.6 - swing, 0.11), color, 1.5, depth));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Layers of rows from the bottom up: `#` a block, `~` water, `_` a slab, `X` lava, `|` a fence.
    struct Map(Vec<Vec<&'static str>>);
    impl Ground for Map {
        fn cell(&mut self, [x, y, z]: Pos) -> Cell {
            let at = |v: i32| usize::try_from(v).ok();
            let c = (|| self.0.get(at(y)?)?.get(at(z)?)?.as_bytes().get(at(x)?))();
            match c {
                Some(b'#') => Cell::Floor(1.0),
                Some(b'|') => Cell::Floor(1.5),
                Some(b'_') => Cell::Floor(0.5),
                Some(b'~') => Cell::Climb,
                Some(b'X') => Cell::Never,
                Some(_) => Cell::Open,
                None if y >= self.0.len() as i32 && x >= 0 && z >= 0 => Cell::Open,
                None => Cell::Never,
            }
        }
    }

    fn go(map: Vec<Vec<&'static str>>, from: P3, to: Pos) -> (Vec<P3>, bool) {
        let mut g = Map(map);
        let mut s = Search::new(&mut g, from, vec![to]);
        let r = s.run(&mut g, || false).unwrap();
        // In little pieces it finds the same.
        let mut s = Search::new(&mut g, from, vec![to]);
        let again = loop {
            if let Some(r) = s.run(&mut g, || true) {
                break r;
            }
        };
        assert_eq!(r, again);
        r
    }

    #[test]
    fn walks_around_a_wall() {
        let floor = vec!["#######"; 5];
        let wall = vec!["...#...", "...#...", "...#...", "...#...", "......."];
        let (way, there) = go(vec![floor, wall.clone(), wall], [0.5, 1.0, 0.5], [6, 1, 0]);
        assert!(there);
        assert!(way.iter().any(|p| p[2] > 4.0), "{way:?}");
        assert!(way.iter().all(|p| p[1] == 1.0));
    }

    #[test]
    fn climbs_stairs_but_not_fences() {
        let floor = vec!["#######"];
        let (way, there) = go(vec![floor.clone(), vec!["..#####"], vec!["...####"]], [0.5, 1.0, 0.5], [6, 3, 0]);
        assert!(there, "{way:?}");
        assert_eq!(way.last().unwrap()[1], 3.0);
        assert!(!go(vec![floor.clone(), vec!["...|..."]], [0.5, 1.0, 0.5], [6, 1, 0]).1);
        // From a slab it is low enough.
        assert!(go(vec![floor, vec![".._|..."]], [0.5, 1.0, 0.5], [6, 1, 0]).1);
    }

    #[test]
    fn swims_and_keeps_off_lava() {
        let deep = vec![vec!["#######"], vec!["##~~~##"], vec!["......."]];
        assert!(go(deep, [0.5, 2.0, 0.5], [6, 2, 0]).1);
        let lava = vec![vec!["#######"], vec!["##XXX##"], vec!["......."]];
        let (way, there) = go(lava, [0.5, 2.0, 0.5], [6, 2, 0]);
        assert!(!there && way.iter().all(|p| p[0] < 2.0), "{way:?}");
    }

    #[test]
    fn blocks_are_what_they_are() {
        let full = |top: f64| [[0.0, 0.0, 0.0, 1.0, top, 1.0]];
        assert_eq!(kind("minecraft:oak_door", &full(1.0)), Cell::Open);
        assert_eq!(kind("minecraft:iron_door", &full(1.0)), Cell::Floor(1.0));
        assert_eq!(kind("minecraft:short_grass", &[]), Cell::Open);
        assert_eq!(kind("minecraft:lava", &[]), Cell::Never);
        assert_eq!(kind("minecraft:oak_fence", &full(1.5)), Cell::Floor(1.5));
        assert_eq!(kind("minecraft:oak_trapdoor", &full(0.1875)), Cell::Floor(0.1875));
        assert_eq!(kind("minecraft:oak_trapdoor", &[[0.0, 0.0, 0.0, 1.0, 1.0, 0.1875]]), Cell::Open);
    }

    /// The Nether: a roof of bedrock over a cave, with one hole.
    struct Nether {
        hole: [i32; 2],
        ladder: bool,
    }
    impl Ground for Nether {
        fn cell(&mut self, [x, y, z]: Pos) -> Cell {
            let hole = [x, z] == self.hole;
            match y {
                _ if x.abs() > 160 || z.abs() > 160 => Cell::Never,
                32..=127 if hole && self.ladder => Cell::Climb,
                123..=127 if !hole => Cell::Floor(1.0),
                ..=31 => Cell::Floor(1.0),
                _ => Cell::Open,
            }
        }
    }

    #[test]
    fn goes_down_the_hole_in_the_nether_roof() {
        for ladder in [false, true] {
            // The hole is the other way from the chest.
            let mut g = Nether { hole: [-70, 20], ladder };
            let start = std::time::Instant::now();
            let mut s = Search::new(&mut g, [0.5, 128.0, 0.5], vec![[60, 32, 0]]);
            let (way, there) = s.run(&mut g, || false).unwrap();
            println!("nether: ladder {ladder}, {} places, {:?}", s.looked, start.elapsed());
            assert!(there, "{} places", s.looked);
            // Down by the middle of the hole, to the floor.
            assert!(way.iter().any(|p| [p[0], p[2]] == [-69.5, 20.5] && p[1] >= 127.0));
            assert!(way.iter().filter(|p| p[1] < 127.0 && p[1] > 36.0).all(|p| [p[0], p[2]] == [-69.5, 20.5]));
            assert_eq!(way.last().unwrap()[1], 32.0);
        }
    }

    #[test]
    fn stairs_are_better_than_a_fall() {
        // Down six: at once to the right, or by steps on the row beside.
        let mut layers = vec![vec!["##########"; 2]];
        for n in 0..6 {
            layers.push(vec!["#.........", ["#######...", "######....", "#####.....", "####......", "###.......", "##........"][n]]);
        }
        let (way, there) = go(layers, [0.5, 7.0, 0.5], [9, 1, 0]);
        assert!(there);
        assert!(way.windows(2).all(|w| w[0][1] - w[1][1] < 1.5), "{way:?}");
    }

    #[test]
    fn a_search_with_no_ground_ends() {
        assert_eq!(go(vec![], [0.5, 1.0, 0.5], [6, 1, 0]), (vec![], false));
    }

    #[test]
    fn nothing_is_drawn_at_the_eyes_of_someone_flying() {
        let way = vec![[0.0, 0.0, 0.0], [10.0, 0.0, 0.0]];
        assert_eq!(shown(&way, [2.0, 0.2, 1.0]), [[2.0, 0.2, 1.0], [2.0, 0.0, 0.0], [10.0, 0.0, 0.0]]);
        // In the air the way stays on the ground, and isn't looked for again for that.
        assert_eq!(shown(&way, [2.0, 20.0, 1.0]), [[2.0, 0.0, 0.0], [10.0, 0.0, 0.0]]);
        assert_eq!(strayed([2.0, 20.0, 1.0], [2.0, 0.0, 0.0], 20.02), 1.0);
        assert_eq!(strayed([2.0, -20.0, 0.0], [2.0, 0.0, 0.0], 20.0), 20.0);
        // Down through a hole, right through the eye, and grazing the ground.
        let trails = Trails { trails: vec![Trail { to: [0; 3], points: vec![[0.0, 40.0, 0.0], [0.0, 0.0, 0.0], [30.0, 0.0, 0.0]], made: 0, until: 0 }], ..Trails::default() };
        let mut style = Style::read(&crate::shots::Fake::new());
        for eye in [[0.0, 21.62, 0.0], [12.0, 0.3, 0.1]] {
            for n in 0..40 {
                style.time = f64::from(n) * 0.05;
                for dashes in [false, true] {
                    let (lines, quads) = trails.draw([eye[0], eye[1] - 1.62, eye[2]], eye, &style, dashes);
                    assert!(quads.len() > 20);
                    let points = lines.iter().flat_map(|l| [l.from, l.to]).chain(quads.iter().flat_map(|q| q.corners));
                    assert!(points.into_iter().all(|p| distance(p, eye) > 1.0));
                }
            }
        }
    }

    #[test]
    fn ants_walk_to_the_end() {
        let way = [[0.0; 3], [10.0, 0.0, 0.0]];
        let (a, b) = (ants(&way, 0.0, 99), ants(&way, 0.1, 99));
        assert!((16..=17).contains(&a.len()), "{}", a.len());
        // A moment later the same ant is that much nearer to the end.
        assert!(b.iter().any(|(p, _)| a.iter().any(|(q, _)| (p[0] - q[0] - 0.1).abs() < 1e-9)));
        assert_eq!(ants(&way, 0.0, 5).len(), 5);
        // Moving the start leaves the rest where it was.
        let c = ants(&[[1.0, 0.0, 0.0], [10.0, 0.0, 0.0]], 0.0, 99);
        assert!((c.last().unwrap().0[0] - a.last().unwrap().0[0]).abs() < 1e-9);
        assert_eq!(nearest(&way, [4.0, 1.0, 0.0]).map(|n| (n.0, n.1, n.2)), Some((0, [4.0, 0.0, 0.0], 1.0)));
    }
}
