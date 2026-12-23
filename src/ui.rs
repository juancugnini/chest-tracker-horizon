//! The menu, one screen for everything, in the look of Sunset's: the items stored (a click on one
//! marks the containers that hold it), the ender chests, the sync server and the settings. The K
//! key and the mod's config page both open it.
//!
//! The screen hooks get a shared host, so closing the screen is left for the next tick
//! ([`Screens::close`]).
use mod_api::client::widgets::{Outcome, TextField, WidgetId, Widgets};
use mod_api::{ClientHost, DrawContext, SettingKind, SettingSpec, SettingValue};
use serde_json::Value;

use crate::words::{say, with};
use crate::bank::Pos;
use crate::index::{Search, Total};
use crate::look::{self, Look, Rect, inside, over};
use crate::{ID, State, center, distance, is_ender, item, style, sync};

const CELL: f32 = 20.0;
/// A slot of a shulker box's preview.
const SLOT: f32 = 18.0;
const CHIP: f32 = 14.0;
const GAP: f32 = 6.0;

#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
pub enum Page {
    #[default]
    Items,
    Ender,
    Sync,
    Highlight,
    Path,
    General,
}

/// The sidebar: a heading, or a page with its icon (of Sunset's icon font).
const SIDEBAR: [(&str, Option<(Page, &str)>); 9] = [
    ("Search", None),
    ("Containers", Some((Page::Items, "\u{e155}"))),
    ("Ender chests", Some((Page::Ender, "\u{e53b}"))),
    ("Share", None),
    ("Sync", Some((Page::Sync, "\u{e157}"))),
    ("Settings", None),
    ("Highlight", Some((Page::Highlight, "\u{e1dd}"))),
    ("Path", Some((Page::Path, "\u{e3bd}"))),
    ("General", Some((Page::General, "\u{e1b1}"))),
];

impl Page {
    fn title(self) -> &'static str {
        SIDEBAR.iter().find(|r| r.1.is_some_and(|p| p.0 == self)).map_or("", |r| say(r.0))
    }

    /// The settings it shows.
    fn settings(self) -> &'static [&'static str] {
        match self {
            Page::Items | Page::Ender => &[],
            Page::Sync => &["sync_seconds", "sync_ender"],
            Page::Highlight => &[
                "style", "colors", "effect_speed", "line_width", "fill_opacity", "highlight_seconds", "color_loose", "color_nested", "pulse",
                "through_walls",
            ],
            Page::Path => &["path", "path_count", "path_style"],
            Page::General => &["distance", "remember", "show_coords", "mark_slots"],
        }
    }

    fn searches(self) -> bool {
        matches!(self, Page::Items | Page::Ender)
    }
}

/// Which places the grid counts.
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug)]
enum Scope {
    #[default]
    Here,
    All,
    Ender,
}

#[derive(Clone, PartialEq, Debug)]
enum Action {
    Go(Page),
    Scope(Scope),
    Mark,
    Clear,
    Enabled,
    Save,
    /// Opens and closes the list of ender chest owners.
    Players,
    /// The owner on this row of the list; the first is everyone.
    Player(usize),
    /// Marks the containers of this item of the grid.
    Item(usize),
    /// A setting gets this value.
    Set(String, SettingValue),
}

/// What a slider moves: a range setting, or the hue or whiteness of a colour one.
#[derive(Clone, PartialEq, Debug)]
enum Slide {
    Range(String),
    Hue(String),
    White(String),
}

/// What the grid was worked out for.
#[derive(PartialEq, Default)]
struct Shown {
    version: u64,
    text: String,
    scope: Scope,
    dim: String,
    owner: Option<String>,
    /// The distance limit and, with one, roughly where the player is.
    radius: i64,
    at: [i64; 3],
}

#[derive(Default)]
pub struct Screens {
    pub close: bool,
    page: Page,
    scope: Scope,
    widgets: Widgets,
    search: Option<WidgetId>,
    url: Option<WidgetId>,
    token: Option<WidgetId>,
    server: Option<WidgetId>,
    /// The switch of the sync page.
    enabled: bool,
    /// What can be pressed, as last drawn.
    hots: Vec<(Rect, Action)>,
    sliders: Vec<(Rect, Slide)>,
    sliding: Option<(Rect, Slide)>,
    /// The text fields as last drawn, with their first shown character.
    fields: Vec<(WidgetId, Rect, usize)>,
    /// The field a press began in.
    selecting: Option<WidgetId>,
    totals: Vec<Total>,
    /// The item of the grid under the mouse.
    hovered: Option<usize>,
    shown: Option<Shown>,
    scroll: f32,
    /// Whose ender chest is shown (its key); None for everyone's.
    owner: Option<String>,
    /// The list of owners is open: their keys, by row.
    picking: bool,
    owners: Vec<String>,
}

/// The value at `t` (0 to 1) of a slider.
fn stepped(t: f64, min: f64, max: f64, step: f64) -> f64 {
    let v = t.clamp(0.0, 1.0) * (max - min) + min;
    (((v - min) / step).round() * step + min).clamp(min, max)
}

fn spec(key: &str) -> Option<SettingSpec> {
    crate::settings().into_iter().find(|s| s.key == key)
}

fn set(host: &dyn ClientHost, key: &str, value: SettingValue) {
    if let Some(kept) = spec(key).and_then(|s| s.store(value)) {
        host.set_setting(ID, key, &kept);
    }
}

fn words(host: &dyn ClientHost, key: &str) -> String {
    host.translate(key).unwrap_or_else(|| key.to_string())
}

/// A count that fits a slot: 999, 1.2k, 34k, 1.5M.
pub fn short(n: i64) -> String {
    let with = |v: f64, unit: &str| if v < 9.95 { format!("{v:.1}{unit}") } else { format!("{v:.0}{unit}") };
    match n {
        ..=999 => n.to_string(),
        1000..=999_499 => with(n as f64 / 1e3, "k"),
        _ => with(n as f64 / 1e6, "M"),
    }
}

/// How many rows of nine show these slots: a shulker box's three, or up to six for a bigger box.
/// None without items.
fn slot_rows(slots: impl Iterator<Item = usize>) -> Option<usize> {
    slots.max().map(|last| (last / 9 + 1).clamp(3, 6))
}

/// The plain words of a text component.
pub fn name_text(v: &Value) -> Option<String> {
    let mut out = String::new();
    fn walk(v: &Value, out: &mut String) {
        match v {
            Value::String(s) => out.push_str(s),
            Value::Array(a) => a.iter().for_each(|v| walk(v, out)),
            Value::Object(o) => {
                if let Some(t) = o.get("text").and_then(Value::as_str) {
                    out.push_str(t);
                }
                if let Some(e) = o.get("extra") {
                    walk(e, out);
                }
            }
            _ => {}
        }
    }
    walk(v, &mut out);
    // Formatting codes don't belong on a label.
    let mut plain = String::new();
    let mut chars = out.chars();
    while let Some(c) = chars.next() {
        if c == '\u{a7}' {
            chars.next();
        } else {
            plain.push(c);
        }
    }
    (!plain.trim().is_empty()).then(|| plain.trim().to_string())
}

fn dimension_name(key: &str) -> String {
    match key {
        "minecraft:overworld" => "Overworld".into(),
        "minecraft:the_nether" => "Nether".into(),
        "minecraft:the_end" => "End".into(),
        k => k.rsplit(':').next().unwrap_or(k).replace('_', " "),
    }
}

impl State {
    pub fn sync_line(&self) -> String {
        if self.server_id.is_none() {
            say("only works on servers, not in singleplayer").into()
        } else if !self.sync.config.enabled {
            say("off").into()
        } else if self.sync.status.is_empty() {
            say("connecting...").into()
        } else {
            self.sync.status.clone()
        }
    }

    fn scope(&self) -> Scope {
        if self.screens.page == Page::Ender { Scope::Ender } else { self.screens.scope }
    }

    /// Opens the menu, where both the key and the config page lead.
    pub fn open_menu(&mut self, host: &dyn ClientHost) {
        self.go(host, Page::Items, "");
    }

    fn go(&mut self, host: &dyn ClientHost, page: Page, search: &str) {
        let mut widgets = Widgets::new();
        let mut field = |max: usize, value: &str| {
            let id = widgets.add_text_field(TextField::new([0.0; 4], max));
            if let Some(f) = widgets.text_field_mut(id) {
                f.set_value(value);
            }
            Some(id)
        };
        let mut next = Screens { page, scope: self.screens.scope, owner: self.screens.owner.take(), ..Screens::default() };
        if page.searches() {
            next.search = field(128, search);
        } else if page == Page::Sync {
            let config = &self.sync.config;
            next.url = field(256, &config.url);
            next.token = field(256, &config.token);
            next.server = field(128, &self.sync_id().unwrap_or_default());
            next.enabled = config.enabled;
        }
        if next.search.is_some() {
            widgets.set_focus(host, next.search);
        }
        next.widgets = widgets;
        self.screens = next;
    }

    fn value(&self, id: Option<WidgetId>) -> String {
        id.and_then(|id| self.screens.widgets.text_field(id)).map(|f| f.value().trim().to_string()).unwrap_or_default()
    }

    fn save_sync(&mut self, host: &dyn ClientHost) {
        let mut config = self.sync.config.clone();
        config.url = self.value(self.screens.url);
        config.token = self.value(self.screens.token);
        config.enabled = self.screens.enabled;
        let typed = self.value(self.screens.server);
        if let Some(world) = self.world.clone() {
            // The server's own id needs no note.
            if typed.is_empty() || Some(&typed) == self.server_id.as_ref() {
                config.ids.remove(&world);
            } else {
                config.ids.insert(world, typed);
            }
        }
        if config.enabled && sync::base_url(&config.url).is_none() {
            self.sync.good = false;
            self.screens.enabled = self.sync.config.enabled;
            self.sync.status = say("the URL is not valid (example: https://sync.example.com)").into();
            return;
        }
        let moved = self.sync_id();
        self.set_sync(host, config);
        if self.sync_id() != moved {
            // Another bank on the sync server: it is told everything from the start.
            self.bank.send_all();
        }
    }

    fn act(&mut self, host: &dyn ClientHost, action: Action) {
        match action {
            Action::Go(page) => {
                let text = self.value(self.screens.search);
                self.go(host, page, &text);
            }
            Action::Scope(scope) => {
                self.screens.scope = scope;
                self.screens.scroll = 0.0;
            }
            Action::Mark => {
                let text = self.value(self.screens.search);
                let words = item::query(&text);
                if !words.is_empty() {
                    self.start_search(host, Search::Words(words), text);
                    self.screens.close = true;
                }
            }
            Action::Clear => self.active = None,
            Action::Enabled => {
                self.screens.enabled = !self.screens.enabled;
                self.save_sync(host);
            }
            Action::Save => self.save_sync(host),
            Action::Players => {
                self.screens.picking = !self.screens.picking;
                self.screens.scroll = 0.0;
            }
            Action::Player(n) => {
                self.screens.owner = n.checked_sub(1).and_then(|n| self.screens.owners.get(n)).cloned();
                self.screens.picking = false;
                self.screens.scroll = 0.0;
            }
            Action::Item(n) => {
                let Some(kind) = self.screens.totals.get(n).map(|t| t.kind.clone()) else { return };
                let name = self.index.kind(&kind).map_or_else(|| "?".to_string(), |k| k.name.clone());
                self.start_search(host, Search::Kind(kind), name);
                self.screens.close = true;
            }
            Action::Set(key, value) => set(host, &key, value),
        }
    }

    // ---- drawing -------------------------------------------------------------------------

    pub fn draw_screen(&mut self, host: &dyn ClientHost, draw: &mut dyn DrawContext, mouse: [f32; 2]) {
        crate::words::follow(host);
        self.screens.hots.clear();
        self.screens.hovered = None;
        self.screens.sliders.clear();
        self.screens.fields.clear();
        let [w, h] = draw.size();
        let look = &mut Look::new(host, draw, mouse);
        let (pw, ph) = ((w - 20.0).min(680.0), (h - 20.0).min(440.0));
        let (px, py) = (((w - pw) / 2.0).floor(), ((h - ph) / 2.0).floor());
        let side = if pw < 380.0 { 84.0 } else { 98.0 };
        look.bordered([px, py, pw, ph], 6.0, look::LINE, look::PANEL);
        look.rounded([px + 1.0, py + 1.0, side, ph - 2.0], 5.0, look::SIDE);
        look.draw.fill([px + side - 5.0, py + 1.0, 6.0, ph - 2.0], look::SIDE);
        look.down(px + side + 1.0, py + 1.0, ph - 2.0);
        self.draw_sidebar(look, [px, py, side, ph]);

        let page = self.screens.page;
        let (x, cw) = (px + side + 9.0, pw - side - 20.0);
        look.text(page.title(), [x + 2.0, py + 9.0], look::BRIGHT, true);
        look.across(px + side + 1.0, py + 26.0, pw - side - 2.0);
        if let Some(id) = self.screens.search {
            let fw = (cw * 0.5).min(170.0);
            let hint = say("Name, enchantment, potion...");
            self.draw_field(look, id, [x + cw - fw, py + 6.0, fw, 15.0], hint, Some("\u{e155}"), false);
        }
        let area = [x, py + 34.0, cw, ph - 42.0];
        let tip = if page.searches() { self.draw_items(look, area) } else { self.draw_cards(look, area) };
        if !tip.is_empty() && !self.draw_contents(look, &tip) {
            look.tooltip(&tip);
        }
    }

    /// The tooltip of a shulker box with items, with its slots as they are inside; false when the
    /// mouse is on anything else.
    fn draw_contents(&self, look: &mut Look, tip: &[String]) -> bool {
        let hovered = self.screens.hovered.and_then(|n| self.screens.totals.get(n));
        let Some(kind) = hovered.and_then(|t| self.index.kind(&t.kind)) else { return false };
        let Some(rows) = slot_rows(kind.contents.iter().map(|c| c.0)) else { return false };
        let [x, y] = look.tooltip_around(tip, [9.0 * SLOT, rows as f32 * SLOT]);
        let place = |slot: usize| [x + (slot % 9) as f32 * SLOT, y + (slot / 9) as f32 * SLOT];
        for slot in 0..rows * 9 {
            let [sx, sy] = place(slot);
            look.rounded([sx + 0.5, sy + 0.5, SLOT - 1.0, SLOT - 1.0], 2.0, look::FIELD);
        }
        for (slot, count, kind) in kind.contents.iter().filter(|c| c.0 < rows * 9) {
            let [sx, sy] = place(*slot);
            match self.index.kind(kind).and_then(|k| k.stack.as_ref()) {
                Some(stack) => {
                    let count = if *count > 1 { short(*count) } else { String::new() };
                    look.draw.gui_draw_item_with(stack, [sx + 1.0, sy + 1.0], Some(&count));
                }
                None => look.text("?", [sx + 6.0, sy + 5.0], 0xFFFF5555, true),
            }
        }
        true
    }

    fn draw_sidebar(&mut self, look: &mut Look, [x, y, w, h]: Rect) {
        look.text("Chest Tracker", [x + 12.0, y + 9.0], look::BRIGHT, true);
        look.rounded([x + 12.0, y + 20.0, 14.0, 1.7], 0.8, look::ACCENT);
        let mut at = y + 30.0;
        for (name, page) in SIDEBAR {
            let name = say(name);
            let Some((page, icon)) = page else {
                look.text(name, [x + 10.0, at + 2.0], look::DIM, false);
                at += 12.0;
                continue;
            };
            let rect = [x + 5.0, at, w - 10.0, 16.0];
            let picked = self.screens.page == page;
            if picked {
                look.rounded(rect, 3.0, look::NAV);
                look.rounded([rect[0], at + 3.0, 1.7, 10.0], 0.8, look::ACCENT);
            } else if over(rect, look.mouse) {
                look.rounded(rect, 3.0, look::CARD);
            }
            look.icon(icon, [x + 11.0, at + 4.0], look::ACCENT);
            look.text(name, [x + 23.0, at + 4.0], if picked { look::BRIGHT } else { look::TEXT }, false);
            self.screens.hots.push((rect, Action::Go(page)));
            at += 18.0;
        }
        if at + 24.0 < y + h {
            let on = self.sync.config.enabled && self.server_id.is_some();
            let (color, sync) = match (on, self.sync.good) {
                (false, _) => (look::DIM, say("Sync off")),
                (_, true) => (look::GOOD, say("Synced")),
                (_, false) => (look::WARN, say("Not synced")),
            };
            look.text(&with("{} saved", &[&self.bank.count()]), [x + 11.0, y + h - 24.0], look::DIM, false);
            look.rounded([x + 11.0, y + h - 11.0, 4.0, 4.0], 2.0, color);
            look.text(sync, [x + 18.0, y + h - 13.0], look::DIM, false);
        }
    }

    /// A text field; `hidden` shows a star for each character.
    fn draw_field(&mut self, look: &mut Look, id: WidgetId, rect: Rect, hint: &str, icon: Option<&str>, hidden: bool) {
        let focused = self.screens.widgets.focused() == Some(id);
        look.bordered(rect, rect[3] / 2.0, if focused { look::PICKED_EDGE } else { look::FIELD }, look::FIELD);
        let y = rect[1] + (rect[3] - 8.0) / 2.0;
        let mut x = rect[0] + 7.0;
        if let Some(icon) = icon {
            look.icon(icon, [x, y], look::DIM);
            x += 12.0;
        }
        let w = rect[0] + rect[2] - 7.0 - x;
        let Some(f) = self.screens.widgets.text_field_mut(id) else { return };
        f.rect = rect;
        let chars: Vec<char> = f.value().chars().map(|c| if hidden { '*' } else { c }).collect();
        let (cursor, (from, to)) = (f.edit.cursor.min(chars.len()), f.edit.selected());
        let part = |a: usize, b: usize| chars[a.min(chars.len())..b.clamp(a.min(chars.len()), chars.len())].iter().collect::<String>();
        // From the first character that lets the cursor be seen.
        let mut start = 0;
        if look.width(&part(0, chars.len()), false) > w {
            while start < cursor && look.width(&part(start, cursor), false) > w - 2.0 {
                start += 1;
            }
        }
        let mut end = chars.len();
        while end > start && look.width(&part(start, end), false) > w {
            end -= 1;
        }
        if focused && from != to {
            let (a, b) = (from.clamp(start, end), to.clamp(start, end));
            let left = look.width(&part(start, a), false);
            let wide = look.width(&part(a, b), false);
            look.draw.fill([x + left, y - 1.0, wide, 10.0], look::PICKED_EDGE);
        }
        if chars.is_empty() {
            let hint = look.fit(hint, w, false);
            look.text(&hint, [x, y], look::DIM, false);
        }
        look.text(&part(start, end), [x, y], look::BRIGHT, false);
        if focused && look.host.millis() / 400 % 2 == 0 {
            let left = look.width(&part(start, cursor), false);
            look.draw.fill([x + left, y - 1.0, 0.7, 10.0], look::BRIGHT);
        }
        self.screens.fields.push((id, [x, rect[1], w, rect[3]], start));
    }

    /// The character of a field under the mouse.
    fn field_char(&self, host: &dyn ClientHost, id: WidgetId, x: f32) -> Option<usize> {
        let (_, rect, start) = self.screens.fields.iter().find(|f| f.0 == id)?;
        let hidden = self.screens.token == Some(id);
        let value = self.screens.widgets.text_field(id)?.value();
        let mut text = String::new();
        let mut n = *start;
        for c in value.chars().skip(*start) {
            let before = host.text_width(&look::styled(&text, false)).unwrap_or(0) as f32;
            text.push(if hidden { '*' } else { c });
            let after = host.text_width(&look::styled(&text, false)).unwrap_or(0) as f32;
            if rect[0] + (before + after) / 2.0 > x {
                break;
            }
            n += 1;
        }
        Some(n)
    }

    fn chip(&mut self, look: &mut Look, rect: Rect, label: &str, picked: bool, action: Option<Action>) {
        look.chip(rect, label, picked, action.is_some());
        self.screens.hots.extend(action.map(|a| (rect, a)));
    }

    /// Works the grid out again when the text, the scope or what is stored changed.
    fn refresh_grid(&mut self) {
        let text = self.value(self.screens.search);
        let radius = if self.scope() == Scope::Ender { 0 } else { self.radius as i64 };
        let at = if radius > 0 { self.pos.map(|v| (v / 4.0).floor() as i64) } else { [0; 3] };
        let (scope, dim, owner) = (self.scope(), self.dim.clone(), self.screens.owner.clone());
        let want = Shown { version: self.index.version, text, scope, dim, owner, radius, at };
        if self.screens.shown.as_ref() == Some(&want) {
            return;
        }
        let (scope, dim) = (want.scope, &want.dim);
        self.screens.totals = self.index.totals(&Search::Words(item::query(&want.text)), |key, pos| match scope {
            Scope::Here => key == dim && self.in_radius(key, pos),
            Scope::All => self.in_radius(key, pos),
            Scope::Ender => is_ender(key) && want.owner.as_ref().is_none_or(|o| o == key),
        });
        self.screens.shown = Some(want);
    }

    fn draw_items(&mut self, look: &mut Look, [x, y, w, h]: Rect) -> Vec<String> {
        self.refresh_grid();
        // On the right, what to do with the search; on the left, where to look.
        let typed = !self.value(self.screens.search).is_empty();
        let (clear, mark) = if w < 270.0 { (say("Clear"), say("Mark")) } else { (say("Clear marks"), say("Mark all")) };
        let mut right = x + w;
        for (label, on, action) in [(clear, self.active.is_some(), Action::Clear), (mark, typed, Action::Mark)] {
            let cw = look.chip_width(label);
            right -= cw;
            self.chip(look, [right, y, cw, CHIP], label, false, on.then_some(action));
            right -= 4.0;
        }
        let mut top = y + CHIP + GAP;
        if self.scope() == Scope::Ender {
            if self.screens.picking {
                self.chip(look, [x, y, look.chip_width(say("Back")), CHIP], say("Back"), true, Some(Action::Players));
                self.draw_owners(look, [x, top, w, h - (top - y)]);
                return Vec::new();
            }
            let (used, name) = self.draw_heads(look, [x, y, w, 0.0], right);
            top = y + used + GAP;
            let tip = self.draw_grid(look, [x, top, w, h - (top - y)]);
            return name.map_or(tip, |n| vec![n]);
        } else {
            let mut left = x;
            for (label, scope) in [(dimension_name(&self.dim), Scope::Here), (say("Everywhere").to_string(), Scope::All)] {
                let cw = look.chip_width(&label).min((right - left).max(20.0));
                self.chip(look, [left, y, cw, CHIP], &label, self.screens.scope == scope, Some(Action::Scope(scope)));
                left += cw + 4.0;
            }
            let bar = [x, top, w, 17.0];
            look.rounded(bar, 4.0, look::CARD);
            let text = if self.radius > 0.0 { with("Up to {} m", &[&self.radius.round()]) } else { say("No limit").to_string() };
            look.text(say("Distance"), [x + 7.0, top + 5.0], look::TEXT, false);
            let from = x + 14.0 + look.width(say("Distance"), false);
            let tw = look.width(&with("Up to {} m", &[&1000]), false);
            look.text(&text, [x + w - 7.0 - tw, top + 5.0], look::DIM, false);
            self.slider(look, [from, top + 4.0, x + w - 14.0 - tw - from, 9.0], self.radius / crate::RADIUS_MAX, Slide::Range("distance".into()), None);
            top += 17.0 + GAP;
        }
        self.draw_grid(look, [x, top, w, h - (top - y)])
    }

    fn slider(&mut self, look: &mut Look, rect: Rect, t: f64, slide: Slide, clip: Option<Rect>) {
        look.slider(rect, t as f32);
        if clip.is_none_or(|c| inside(rect, c).is_some_and(|r| r[3] > 4.0)) {
            self.screens.sliders.push((rect, slide));
        }
    }

    /// The name of an ender chest's owner, from its key.
    fn owner_name(&self, key: &str) -> String {
        let uuid = key.rsplit('/').next().unwrap_or("");
        if uuid == self.me.uuid {
            with("{} (you)", &[&self.me.name])
        } else {
            self.bank.owners.get(uuid).cloned().unwrap_or_else(|| with("player {}", &[&uuid.get(..8).unwrap_or(uuid)]))
        }
    }

    /// The ender chests known, as (owner's name, key): the player's own first.
    fn ender_owners(&self) -> Vec<(String, String)> {
        let mut owners: Vec<_> = self.bank.keys.keys().filter(|k| is_ender(k)).map(|k| (self.owner_name(k), k.clone())).collect();
        owners.sort_by_key(|(name, key)| (!key.ends_with(&self.me.uuid), name.to_lowercase()));
        owners
    }

    /// ALL and the head of each player whose ender chest is known, to pick whose to show. The
    /// first row ends at `right`. Gives the height used, and the name of the one under the mouse.
    fn draw_heads(&mut self, look: &mut Look, [x, y, w, _]: Rect, right: f32) -> (f32, Option<String>) {
        const SIDE: f32 = 17.0;
        let owners = self.ender_owners();
        self.screens.owners = owners.iter().map(|o| o.1.clone()).collect();
        let all = look.chip_width(say("ALL"));
        self.chip(look, [x, y + 1.5, all, CHIP], say("ALL"), self.screens.owner.is_none(), Some(Action::Player(0)));
        let (mut at, mut row) = ([x + all + 5.0, y], 0);
        let mut hovered = None;
        let count = owners.len();
        for (n, (name, key)) in owners.into_iter().enumerate() {
            let end = if row == 0 { right } else { x + w };
            if at[0] + SIDE > end {
                row += 1;
                at = [x, at[1] + SIDE + 3.0];
            }
            // Too many for a few rows: the rest are in a list.
            if row == 3 && at[0] + SIDE * 4.0 > x + w && n + 1 < count {
                let label = format!("+{}", count - n);
                self.chip(look, [at[0], at[1] + 1.5, look.chip_width(&label), CHIP], &label, false, Some(Action::Players));
                break;
            }
            let rect = [at[0], at[1], SIDE, SIDE];
            let hot = over(rect, look.mouse);
            if self.screens.owner.as_ref() == Some(&key) {
                look.rounded(rect, 3.0, look::ACCENT);
            } else if hot {
                look.rounded(rect, 3.0, 0xFF55555A);
            }
            let uuid = key.rsplit('/').next().unwrap_or("");
            let nick = if uuid == self.me.uuid { Some(&self.me.name) } else { self.bank.owners.get(uuid) };
            look.head(rect, uuid, nick.map(String::as_str));
            self.screens.hots.push((rect, Action::Player(n + 1)));
            if hot {
                hovered = Some(name);
            }
            at[0] += SIDE + 3.0;
        }
        (row as f32 * (SIDE + 3.0) + SIDE, hovered)
    }

    /// The players whose ender chest is known, to pick one; the search box narrows them down.
    fn draw_owners(&mut self, look: &mut Look, [x, top, w, area]: Rect) {
        let query = item::query(&self.value(self.screens.search));
        let mut owners = self.ender_owners();
        let named = |n: &str| query.iter().all(|q| item::plain(n).contains(q.as_str()));
        if owners.iter().any(|(n, _)| named(n)) {
            owners.retain(|(n, _)| named(n));
        }
        self.screens.owners = owners.iter().map(|o| o.1.clone()).collect();
        let row = 20.0;
        let content = (owners.len() + 1) as f32 * row;
        self.screens.scroll = self.screens.scroll.clamp(0.0, (content - area).max(0.0));
        // Whole rows only, so nothing is pressed through the list's edge.
        let skip = (self.screens.scroll / row).ceil() as usize;
        let names = std::iter::once((say("All players").to_string(), None)).chain(owners.into_iter().map(|o| (o.0, Some(o.1))));
        for (n, (name, key)) in names.enumerate().skip(skip) {
            let rect = [x, top + (n - skip) as f32 * row, w, row - 3.0];
            if rect[1] + row > top + area + 3.0 {
                break;
            }
            let picked = self.screens.owner == key;
            let color = if picked { look::NAV } else if over(rect, look.mouse) { look::HOVER } else { look::CARD };
            look.rounded(rect, 4.0, color);
            let name = look.fit(&name, w - 16.0, false);
            look.text(&name, [x + 8.0, rect[1] + 5.0], if picked { look::BRIGHT } else { look::TEXT }, false);
            self.screens.hots.push((rect, Action::Player(n)));
        }
        look.scroll_bar([x, top, w, area], content, self.screens.scroll);
    }

    /// The items; gives the words about the one under the mouse.
    fn draw_grid(&mut self, look: &mut Look, [x, top, w, h]: Rect) -> Vec<String> {
        look.rounded([x, top, w, h], 4.0, look::CARD);
        let columns = ((w - 8.0) / CELL).floor().max(1.0);
        let x0 = (x + (w - columns * CELL) / 2.0).floor();
        let area = [x0, top + 4.0, columns * CELL, h - 8.0];
        let content = (self.screens.totals.len() as f32 / columns).ceil() * CELL;
        self.screens.scroll = self.screens.scroll.clamp(0.0, (content - area[3]).max(0.0));
        if self.screens.totals.is_empty() {
            let text = match self.scope() {
                _ if self.bank.count() == 0 => say("Nothing saved yet: open a chest"),
                Scope::Ender => say("No match in the ender chests known"),
                _ if self.radius > 0.0 => say("No match within that distance"),
                _ => say("No match"),
            };
            let tw = look.width(text, false);
            look.text(text, [x + (w - tw) / 2.0, top + (h / 2.0 - 4.0).min(40.0)], look::DIM, false);
        }
        let nested = 0xFF00_0000 | style::Style::read(look.host).plain(true);
        let mut hovered = None;
        let _ = look.draw.push_clip(area);
        for (n, t) in self.screens.totals.iter().enumerate() {
            let (col, row) = (n as f32 % columns, (n as f32 / columns).floor());
            let cell = [x0 + col * CELL, area[1] + row * CELL - self.screens.scroll, CELL, CELL];
            let Some(rect) = inside(cell, area) else { continue };
            let [cx, cy, ..] = cell;
            if over(rect, look.mouse) {
                hovered = Some(n);
                look.rounded(cell, 3.0, look::HOVER);
            }
            self.screens.hots.push((rect, Action::Item(n)));
            match self.index.kind(&t.kind).and_then(|k| k.stack.as_ref()) {
                Some(stack) => {
                    let count = if t.count > 1 { short(t.count) } else { String::new() };
                    look.draw.gui_draw_item_with(stack, [cx + 2.0, cy + 2.0], Some(&count));
                }
                None => look.text("?", [cx + 7.0, cy + 6.0], 0xFFFF5555, true),
            }
            if t.nested {
                // Only inside shulkers or bundles.
                look.rounded([cx + 1.0, cy + 1.0, 4.0, 4.0], 2.0, nested);
            }
        }
        let _ = look.draw.pop_clip();
        look.scroll_bar([x, area[1], w, area[3]], content, self.screens.scroll);
        let coords = look.host.setting_bool("show_coords").unwrap_or(false);
        self.screens.hovered = hovered;
        hovered.map(|n| self.item_tip(n, coords)).unwrap_or_default()
    }

    fn item_tip(&self, n: usize, coords: bool) -> Vec<String> {
        let Some(t) = self.screens.totals.get(n) else { return Vec::new() };
        let mut out = Vec::new();
        let name = self.index.kind(&t.kind).map_or("?", |k| k.name.as_str());
        out.push(name.to_string());
        // Told apart from its namesakes by what it carries.
        if let Some(extra) = self.index.kind(&t.kind).and_then(|_| enchantments(&t.kind)) {
            out.extend(extra);
        }
        out.push(if t.containers == 1 { with("{} in 1 container", &[&t.count]) } else { with("{} in {} containers", &[&t.count, &t.containers]) });
        let mut places: Vec<_> = self
            .index
            .hits(&Search::Kind(t.kind.clone()))
            .into_iter()
            // The ones the grid counts.
            .filter(|h| match self.scope() {
                Scope::Here => h.key == self.dim && self.in_radius(&h.key, h.pos),
                Scope::All => self.in_radius(&h.key, h.pos),
                Scope::Ender => is_ender(&h.key) && self.screens.owner.as_ref().is_none_or(|o| *o == h.key),
            })
            .map(|h| {
                let others = self.bank.get(&h.key, h.pos).map_or(&[] as &[Pos], |r| &r.others);
                (if h.key == self.dim { distance(self.pos, center(h.pos, others)) } else { f64::INFINITY }, h)
            })
            .collect();
        places.sort_by(|a, b| a.0.total_cmp(&b.0));
        let more = places.len().saturating_sub(5);
        for (d, h) in places.into_iter().take(5) {
            let inside = if h.nested { say(", in a shulker box") } else { "" };
            out.push(if is_ender(&h.key) {
                let whose = if h.key.ends_with(&self.me.uuid) { say("your ender chest").to_string() } else { with("{}'s ender chest", &[&self.owner_name(&h.key)]) };
                format!("  {}: {whose}{inside}", h.count)
            } else {
                let at = if d.is_finite() { format!("{d:.0} m") } else { dimension_name(&h.key) };
                let place = if coords { format!(" ({} {} {})", h.pos[0], h.pos[1], h.pos[2]) } else { String::new() };
                format!("  {}: {at}{place}{inside}", h.count)
            });
        }
        if more > 0 {
            out.push(format!("  {}", with("and {} more", &[&more])));
        }
        out.push(say("Click: mark these containers").into());
        out
    }

    // ---- pages of cards ------------------------------------------------------------------

    fn draw_cards(&mut self, look: &mut Look, area: Rect) -> Vec<String> {
        let [x, top, w, h] = area;
        let _ = look.draw.push_clip([x - 1.0, top - 1.0, w + 2.0, h + 2.0]);
        let mut y = top - self.screens.scroll;
        let from = y;
        match self.screens.page {
            Page::Sync => y = self.draw_sync(look, [x, y, w, 0.0], area),
            Page::Highlight => y = draw_preview(look, [x, y, w, 74.0], area),
            _ => {}
        }
        let mut tip = Vec::new();
        // Two to a row, but for the choices, which take one each.
        let columns = if w >= 330.0 { 2 } else { 1 };
        let cw = ((w - (columns - 1) as f32 * GAP) / columns as f32).floor();
        let (mut col, mut tall) = (0, 0.0_f32);
        let specs = crate::settings();
        for spec in self.screens.page.settings().iter().filter_map(|k| specs.iter().find(|s| s.key == *k)) {
            let wide = matches!(spec.kind, SettingKind::Choice { .. });
            if col > 0 && (wide || col == columns) {
                y += tall + GAP;
                (col, tall) = (0, 0.0);
            }
            let rect = [x + col as f32 * (cw + GAP), y, if wide { w } else { cw }, 0.0];
            let used = self.draw_setting(look, spec, rect, area, &mut tip);
            if wide {
                y += used + GAP;
            } else {
                tall = tall.max(used);
                col += 1;
            }
        }
        y += tall;
        let _ = look.draw.pop_clip();
        let content = y - from;
        self.screens.scroll = self.screens.scroll.clamp(0.0, (content - h).max(0.0));
        look.scroll_bar(area, content, self.screens.scroll);
        tip
    }

    /// A setting's card, as tall as what it gives back.
    fn draw_setting(&mut self, look: &mut Look, spec: &SettingSpec, [x, y, w, _]: Rect, area: Rect, tip: &mut Vec<String>) -> f32 {
        let host = look.host;
        let key = spec.key.as_str();
        let label = words(host, &spec.label);
        let about = spec.tooltip.as_deref().map(|t| words(host, t)).unwrap_or_default();
        // The options of a choice, in rows of chips.
        let mut chips = Vec::new();
        let mut h = 31.0;
        if let SettingKind::Choice { options, .. } = &spec.kind {
            let (mut cx, mut cy) = (x + 7.0, y + 19.0);
            for option in options {
                let text = words(host, option);
                let cw = look.chip_width(&text);
                if cx + cw > x + w - 7.0 && cx > x + 7.0 {
                    (cx, cy) = (x + 7.0, cy + CHIP + 4.0);
                }
                chips.push(([cx, cy, cw, CHIP], text));
                cx += cw + 4.0;
            }
            h = cy + CHIP + 6.0 - y;
        } else if matches!(spec.kind, SettingKind::Color { .. }) {
            h = 41.0;
        }
        look.rounded([x, y, w, h], 4.0, look::CARD);
        look.across(x + 7.0, y + 15.5, w - 14.0);
        let head = [x, y, w, 15.0];
        if inside(head, area).is_some_and(|r| over(r, look.mouse)) {
            *tip = vec![label.clone()];
            tip.extend(look.wrap(&about, 190.0));
        }
        let mut end = x + w - 7.0;
        match &spec.kind {
            SettingKind::Toggle { default } => {
                let on = host.setting_bool(key).unwrap_or(*default);
                end -= 19.0;
                look.switch([end, y + 3.0], on);
                let about = look.fit(&about, w - 14.0, false);
                look.text(&about, [x + 7.0, y + 19.5], look::DIM, false);
                self.press_in([x, y, w, h], area, Action::Set(key.to_string(), SettingValue::Toggle(!on)));
            }
            SettingKind::Choice { default, .. } => {
                let now = host.setting_choice(key).map_or(*default, |n| n as usize);
                for (n, (rect, text)) in chips.into_iter().enumerate() {
                    look.chip(rect, &text, n == now, true);
                    self.press_in(rect, area, Action::Set(key.to_string(), SettingValue::Choice(n)));
                }
            }
            SettingKind::Range { min, max, default, .. } => {
                let now = host.setting_f64(key).unwrap_or(*default);
                let text = if key == "distance" && now == 0.0 { say("No limit").to_string() } else { format!("{now}") };
                end -= look.width(&text, false);
                look.text(&text, [end, y + 4.5], look::ACCENT, false);
                self.slider(look, [x + 7.0, y + 19.0, w - 14.0, 9.0], (now - min) / (max - min), Slide::Range(key.to_string()), Some(area));
            }
            SettingKind::Color { default } => {
                let now = host.setting_color(key).unwrap_or(*default);
                end -= 14.0;
                look.rounded([end, y + 3.5, 14.0, 8.0], 4.0, 0xFF00_0000 | now);
                let (hue, sat) = look::hue_of(now);
                let bar = |i: f32| [x + 7.0, y + 19.0 + i * 11.0, w - 14.0, 8.0];
                let parts = 36;
                for (row, t) in [(0.0, hue / 360.0), (1.0, 1.0 - sat)] {
                    let r = bar(row);
                    for i in 0..parts {
                        let at = (f64::from(i) + 0.5) / f64::from(parts);
                        let color = if row == 0.0 { look::from_hue(at * 360.0, 1.0) } else { look::from_hue(hue, 1.0 - at) };
                        let pw = r[2] / parts as f32;
                        look.draw.fill([r[0] + i as f32 * pw, r[1] + 2.0, r[2] - i as f32 * pw, 4.0], 0xFF00_0000 | color);
                    }
                    look.rounded([r[0] + (r[2] - 6.0) * t as f32, r[1] + 1.0, 6.0, 6.0], 3.0, 0xFFFFFFFF);
                    if inside(r, area).is_some_and(|c| c[3] > 4.0) {
                        let slide = if row == 0.0 { Slide::Hue(key.to_string()) } else { Slide::White(key.to_string()) };
                        self.screens.sliders.push((r, slide));
                    }
                }
            }
            _ => {}
        }
        let label = look.fit(&label, end - x - 12.0, true);
        look.text(&label, [x + 7.0, y + 4.5], look::TEXT, true);
        h
    }

    /// What can be pressed on a page that scrolls.
    fn press_in(&mut self, rect: Rect, area: Rect, action: Action) {
        self.screens.hots.extend(inside(rect, area).map(|r| (r, action)));
    }

    fn draw_sync(&mut self, look: &mut Look, [x, mut y, w, _]: Rect, area: Rect) -> f32 {
        let on = self.screens.enabled;
        let color = if !self.sync.config.enabled { look::DIM } else if self.sync.good { look::GOOD } else { look::WARN };
        let lines = look.wrap(&with("Status: {}", &[&self.sync_line()]), w - 24.0);
        let h = 20.0 + lines.len() as f32 * 10.0;
        look.rounded([x, y, w, h], 4.0, look::CARD);
        look.text(say("Sync with other players"), [x + 7.0, y + 4.5], look::TEXT, true);
        look.switch([x + w - 26.0, y + 3.0], on);
        look.across(x + 7.0, y + 15.5, w - 14.0);
        look.rounded([x + 7.0, y + 21.0, 4.0, 4.0], 2.0, color);
        for (i, line) in lines.iter().enumerate() {
            look.text(line, [x + 15.0, y + 19.0 + i as f32 * 10.0], look::DIM, false);
        }
        if self.server_id.is_some() {
            self.press_in([x, y, w, 16.0], area, Action::Enabled);
        }
        y += h + GAP;

        let fields = [
            (self.screens.url, say("Server URL"), say("https://sync.example.com")),
            (self.screens.token, say("Key"), say("the same for everyone")),
            (self.screens.server, say("Id of this Minecraft server"), say("the same for everyone")),
        ];
        let h = fields.len() as f32 * 19.0 + 25.0;
        look.rounded([x, y, w, h], 4.0, look::CARD);
        let names = fields.iter().map(|f| look.width(f.1, false)).fold(0.0, f32::max).min(w * 0.45);
        y += 6.0;
        for (id, label, hint) in fields {
            let label = look.fit(label, names, false);
            look.text(&label, [x + 7.0, y + 4.0], look::TEXT, false);
            if let Some(id) = id {
                let left = x + 14.0 + names;
                self.draw_field(look, id, [left, y, x + w - 7.0 - left, 15.0], hint, None, Some(id) == self.screens.token);
            }
            y += 19.0;
        }
        let bw = look.chip_width(say("Save"));
        let save = [x + w - 7.0 - bw, y, bw, CHIP];
        look.chip(save, say("Save"), true, true);
        self.press_in(save, area, Action::Save);
        y + 19.0 + GAP
    }

    // ---- input ---------------------------------------------------------------------------

    fn slide(&mut self, host: &dyn ClientHost, at: [f32; 2]) {
        let Some(([x, _, w, _], slide)) = self.screens.sliding.clone() else { return };
        let t = f64::from((at[0] - x - 3.5) / (w - 7.0));
        match slide {
            Slide::Range(key) => {
                let Some(SettingKind::Range { min, max, step, .. }) = spec(&key).map(|s| s.kind) else { return };
                let v = stepped(t, min, max, step);
                if host.setting_f64(&key) != Some(v) {
                    set(host, &key, SettingValue::Range(v));
                }
                if key == "distance" {
                    self.radius = v;
                    self.screens.scroll = 0.0;
                }
            }
            Slide::Hue(key) | Slide::White(key) if host.setting_color(&key).is_none() => drop(key),
            Slide::Hue(key) => {
                let now = host.setting_color(&key).unwrap_or(0);
                // A white has no hue to turn: it gets a little.
                let next = look::from_hue(stepped(t, 0.0, 355.0, 5.0), look::hue_of(now).1.max(0.2));
                if next != now {
                    set(host, &key, SettingValue::Color(next));
                }
            }
            Slide::White(key) => {
                let now = host.setting_color(&key).unwrap_or(0);
                // Not all the way, so its hue isn't forgotten.
                let next = look::from_hue(look::hue_of(now).0, 1.0 - stepped(t, 0.0, 0.95, 0.05));
                if next != now {
                    set(host, &key, SettingValue::Color(next));
                }
            }
        }
    }

    pub fn press(&mut self, host: &dyn ClientHost, at: [f32; 2], button: i32, modifiers: u32) -> bool {
        self.screens.selecting = None;
        if self.screens.widgets.mouse_pressed(host, at, button, modifiers).handled() {
            // The fields are drawn here and not by the game, so where the press fell is worked
            // out here too.
            if let Some(id) = self.screens.widgets.focused()
                && let Some(n) = self.field_char(host, id, at[0])
                && let Some(f) = self.screens.widgets.text_field_mut(id)
            {
                f.edit.set_cursor(n, modifiers & 1 != 0);
                self.screens.selecting = Some(id);
            }
            return true;
        }
        if button != 0 {
            return true;
        }
        if let Some(s) = self.screens.sliders.iter().find(|s| over(s.0, at)) {
            self.screens.sliding = Some(s.clone());
            self.slide(host, at);
        } else if let Some(action) = self.screens.hots.iter().find(|h| over(h.0, at)).map(|h| h.1.clone()) {
            self.act(host, action);
        }
        true
    }

    pub fn release(&mut self, button: i32) -> bool {
        self.screens.selecting = None;
        self.screens.sliding.take().is_some() | self.screens.widgets.mouse_released(button).handled()
    }

    pub fn drag(&mut self, host: &dyn ClientHost, at: [f32; 2]) -> bool {
        if self.screens.sliding.is_some() {
            self.slide(host, at);
        } else if let Some(id) = self.screens.selecting
            && let Some(n) = self.field_char(host, id, at[0])
            && let Some(f) = self.screens.widgets.text_field_mut(id)
        {
            f.edit.set_cursor(n, true);
        }
        true
    }

    pub fn scroll(&mut self, by: f64) -> bool {
        self.screens.scroll -= by as f32 * CELL;
        true
    }

    pub fn key(&mut self, host: &dyn ClientHost, key: &str, modifiers: u32) -> bool {
        if key == "key.keyboard.escape" {
            return false;
        }
        // The key's text can't be copied out of its field.
        if modifiers & 2 != 0 && matches!(key, "key.keyboard.c" | "key.keyboard.x") && self.screens.widgets.focused() == self.screens.token {
            return self.screens.token.is_some();
        }
        match self.screens.widgets.key_pressed(host, key, modifiers) {
            Outcome::Submitted(_) => {
                self.act(host, if self.screens.page.searches() { Action::Mark } else { Action::Save });
                true
            }
            Outcome::Changed(_) => {
                self.typed_in();
                true
            }
            o => o.handled() || !key.starts_with("key.keyboard.f"),
        }
    }

    pub fn typed(&mut self, host: &dyn ClientHost, c: char) -> bool {
        self.typed_in();
        self.screens.widgets.char_typed(host, c).handled()
    }

    /// A search starts its results from the top.
    fn typed_in(&mut self) {
        if self.screens.page.searches() {
            self.screens.scroll = 0.0;
        }
    }
}

/// Two little chests with the highlight as it is set: the item loose, and inside a shulker.
fn draw_preview(look: &mut Look, [x, y, w, h]: Rect, area: Rect) -> f32 {
    look.rounded([x, y, w, h], 4.0, look::CARD);
    look.text(say("Preview"), [x + 7.0, y + 4.5], look::TEXT, true);
    let style = style::Style::read(look.host);
    if let Some(clip) = inside([x, y, w, h], area) {
        let _ = look.draw.push_clip(clip);
        for (i, (label, nested)) in [(say("Loose"), false), (say("In a shulker box"), true)].into_iter().enumerate() {
            let middle = x + w * (0.3 + 0.4 * i as f32);
            // Seen from a corner, a little from above.
            let flat = |p: [f64; 3]| {
                let [a, b, c] = p.map(|v| (v - 0.5) as f32 * 25.0);
                [middle + (a - c) * 0.866, y + 36.0 + (a + c) * 0.5 - b]
            };
            for (face, color) in [
                ([[0.06, 0.88, 0.06], [0.94, 0.88, 0.06], [0.94, 0.88, 0.94], [0.06, 0.88, 0.94]], 0xFF8A6231),
                ([[0.06, 0.0, 0.94], [0.94, 0.0, 0.94], [0.94, 0.88, 0.94], [0.06, 0.88, 0.94]], 0xFF6E4C24),
                ([[0.94, 0.0, 0.06], [0.94, 0.0, 0.94], [0.94, 0.88, 0.94], [0.94, 0.88, 0.06]], 0xFF553A1B),
            ] {
                look.draw.quad(face.map(flat), color);
            }
            let (lines, quads) = style.draw(&[([0.0; 3], [1.0; 3], nested)]);
            for q in quads {
                look.draw.quad(q.corners.map(flat), q.color);
            }
            for l in lines {
                look.stroke(flat(l.from), flat(l.to), l.width, l.color);
            }
            let tw = look.width(label, false);
            look.text(label, [middle - tw / 2.0, y + h - 10.0], look::DIM, false);
        }
        let _ = look.draw.pop_clip();
    }
    y + h + GAP
}

/// `efficiency 5`, `unbreaking 3`... of an item's kind.
fn enchantments(kind: &str) -> Option<Vec<String>> {
    let v: Value = serde_json::from_str(&kind[kind.find('{')?..]).ok()?;
    let mut out = Vec::new();
    for c in ["minecraft:enchantments", "minecraft:stored_enchantments"] {
        let Some(value) = v.get(c).and_then(|c| c.get("value")) else { continue };
        for (id, level) in value.get("levels").unwrap_or(value).as_object()? {
            out.push(format!("  {} {level}", id.rsplit(':').next().unwrap_or(id).replace('_', " ")));
        }
    }
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn counts_fit_a_slot() {
        for (n, s) in [(64, "64"), (999, "999"), (1234, "1.2k"), (34_500, "34k"), (999_499, "999k"), (1_500_000, "1.5M")] {
            assert_eq!(short(n), s);
        }
    }

    #[test]
    fn a_preview_has_the_rows_of_its_box() {
        assert_eq!(slot_rows([].into_iter()), None);
        assert_eq!(slot_rows([0].into_iter()), Some(3));
        assert_eq!(slot_rows([26, 3].into_iter()), Some(3));
        assert_eq!(slot_rows([27].into_iter()), Some(4));
        assert_eq!(slot_rows([usize::MAX].into_iter()), Some(6));
    }

    #[test]
    fn sliders_reach_both_ends() {
        assert_eq!((stepped(-1.0, 0.0, 1000.0, 10.0), stepped(0.5, 0.0, 1000.0, 10.0), stepped(2.0, 0.0, 1000.0, 10.0)), (0.0, 500.0, 1000.0));
        assert_eq!(stepped(0.1234, 0.0, 1000.0, 10.0), 120.0);
        assert_eq!((stepped(0.0, 0.25, 3.0, 0.25), stepped(1.0, 0.25, 3.0, 0.25)), (0.25, 3.0));
    }

    #[test]
    fn every_setting_is_on_one_page() {
        let mut shown: Vec<&str> = [Page::Sync, Page::Highlight, Page::Path, Page::General].iter().flat_map(|p| p.settings()).copied().collect();
        shown.sort_unstable();
        let mut all: Vec<String> = crate::settings().into_iter().map(|s| s.key).collect();
        all.sort_unstable();
        assert_eq!(shown, all);
    }

    #[test]
    fn names_are_plain_words() {
        assert_eq!(name_text(&json!({"text": "\u{a7}aBase ", "extra": [{"text": "norte"}]})).unwrap(), "Base norte");
        assert_eq!(name_text(&json!("Cofre")).unwrap(), "Cofre");
        assert!(name_text(&json!("  ")).is_none());
    }

    #[test]
    fn enchantments_of_a_kind() {
        let k = crate::item::kind(&json!({"id": "minecraft:bow", "components": {"minecraft:enchantments": {"op": "set", "value": {"minecraft:power": 5}}}}));
        assert_eq!(enchantments(&k).unwrap(), ["  power 5"]);
        assert!(enchantments("minecraft:dirt").is_none());
    }

    #[test]
    fn the_mod_id_is_the_manifests() {
        assert!(include_str!("../horizon-mod.toml").contains(&format!("id = \"{}\"", crate::ID)));
    }
}
