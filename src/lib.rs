//! Chest Tracker for Sunset (Horizon): remembers what is in every container the player opens,
//! finds items in them (inside shulker boxes and bundles too, and by name, enchantment, potion or
//! any other component), shows the matching containers through walls, and shares it all with other
//! players through a CMSync v2 server, the one the Java mod "chesttrackermultiplayersync" uses.
//!
//! This is an implementation of that protocol, not a port of the mod.
mod bank;
mod http;
mod index;
mod item;
mod look;
mod path;
#[cfg(test)]
mod shots;
mod style;
mod sync;
mod time;
mod ui;
mod words;
mod world;

use std::collections::{BTreeMap, HashSet};
use std::ops::Bound;
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};

use mod_api::{
    ClientHost, ClientLevelUnloadEvent, ClientPacketEvent, ClientPlayerLoggingOutEvent, ClientTickPostEvent, Command, CommandEvent,
    ConfigFileError, ConfigPath, Flow, Hand, Hooks, HostSide, ItemStack, KeyConflictContext, KeyRegistration, LevelRef, MenuRef,
    RegisterClientCommandsEvent, RegistrationContext, Registrar, RenderGuiPostEvent, RightClickBlockEvent, ScreenCharTypedPreEvent,
    ScreenClosingEvent, ScreenKeyPressedPreEvent, ScreenMouseButtonPressedPreEvent, ScreenMouseButtonReleasedPreEvent,
    ScreenMouseDraggedPreEvent, ScreenMouseScrolledPreEvent, ScreenRenderPostEvent, SettingSpec, SubmitCustomGeometryEvent, Text,
};
use serde_json::{Value, json};

use bank::{Bank, Pos, Record};
use index::{Hit, Index, Search};
use sync::{Identity, Job, Outcome, Worker};
use words::{say, with};

pub const ID: &str = "chesttracker";

const KEY_OPEN: &str = "open";
const KEY_CLEAR: &str = "clear_highlight";

/// A menu belongs to the block clicked at most this long before it opened.
const CLICK_MS: u64 = 3000;
/// A container is gone when its block has been missing this long: a break the server takes back
/// is undone sooner.
const GONE_MS: u64 = 1500;
/// Remembered places looked at each tick.
const CHECKS: usize = 256;
/// Containers drawn at once, the nearest ones.
const SHOWN: usize = 150;
/// The distance slider's end and step, in blocks.
pub(crate) const RADIUS_MAX: f64 = 1000.0;
pub(crate) const RADIUS_STEP: f64 = 10.0;
/// Time a tick may spend bringing the index up to date.
const INDEX_MS: u64 = 3;

/// The container whose menu is open.
struct Open {
    menu: MenuRef,
    key: String,
    at: world::Container,
    name: Option<Value>,
    /// Slots that are the container's.
    count: usize,
    ticks: u32,
    seen: Option<Vec<Option<ItemStack>>>,
    /// Slots with what is being searched, for the search and contents they were worked out for.
    /// True for a shulker box or bundle that has it inside.
    marked: Vec<(usize, bool)>,
    marked_for: Option<Search>,
}

/// A shulker box being placed, with what it holds.
struct Placing {
    at: Vec<Pos>,
    items: Vec<Value>,
    name: Option<Value>,
    until: u64,
}

/// How to sync; kept in `sync.json`, never in the game's settings or the log.
#[derive(Clone, Default, PartialEq)]
pub(crate) struct SyncConfig {
    pub enabled: bool,
    pub url: String,
    pub token: String,
    /// Server ids typed by hand, by world folder.
    pub ids: BTreeMap<String, String>,
}

impl SyncConfig {
    fn load(bytes: &[u8]) -> Option<Self> {
        let v: Value = serde_json::from_slice(bytes).ok()?;
        let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let ids = v.get("server_ids").and_then(Value::as_object).into_iter().flatten();
        Some(Self {
            enabled: v.get("enabled").and_then(Value::as_bool).unwrap_or(false),
            url: text("url"),
            token: text("token"),
            ids: ids.filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string()))).collect(),
        })
    }

    fn save(&self) -> Vec<u8> {
        json!({"enabled": self.enabled, "url": self.url, "token": self.token, "server_ids": self.ids}).to_string().into_bytes()
    }
}

#[derive(Default)]
struct SyncState {
    config: SyncConfig,
    loaded: bool,
    worker: Worker,
    next: u64,
    failures: u32,
    greeted: bool,
    status: String,
    good: bool,
    /// An error already told in chat, so it isn't repeated every round.
    told: String,
}

pub(crate) struct Active {
    pub search: Search,
    pub label: String,
    pub since: u64,
    hits: Vec<Hit>,
    version: Option<u64>,
}

#[derive(Default)]
struct State {
    /// The world's folder in the data files, while in one.
    world: Option<String>,
    /// The sync protocol's name of the server; None in single player.
    server_id: Option<String>,
    me: Identity,
    dim: String,
    pos: [f64; 3],
    now: u64,
    bank: Bank,
    /// The bank's file couldn't be read: it is never written over.
    locked: bool,
    saved_at: u64,
    index: Index,
    menu: Option<MenuRef>,
    open: Option<Open>,
    clicked: Option<(world::Container, u64)>,
    placing: Option<Placing>,
    /// Only what is within this many blocks is shown; 0 for no limit.
    radius: f64,
    /// The mod's config page was opened: the menu opens in its place.
    menu_wanted: bool,
    /// Places whose block was there since this level loaded, and those where it isn't now.
    confirmed: HashSet<Pos>,
    missing: BTreeMap<Pos, (Pos, u64)>,
    cursor: Option<Pos>,
    /// The level all of the above is about.
    level: Option<LevelRef>,
    active: Option<Active>,
    sync: SyncState,
    screens: ui::Screens,
    trails: path::Trails,
    said: Vec<String>,
}

fn settings() -> Vec<SettingSpec> {
    let label = |k: &str| format!("{ID}.setting.{k}");
    let tip = |k: &str| format!("{ID}.setting.{k}.tooltip");
    let mut all = vec![
        SettingSpec::range("distance", label("distance"), 0.0, RADIUS_MAX, RADIUS_STEP, 0.0).tooltip(tip("distance")),
        SettingSpec::toggle("show_coords", label("show_coords"), false).tooltip(tip("show_coords")),
        SettingSpec::toggle("remember", label("remember"), true).tooltip(tip("remember")),
        SettingSpec::range("highlight_seconds", label("highlight_seconds"), 5.0, 600.0, 5.0, 60.0).tooltip(tip("highlight_seconds")),
        SettingSpec::toggle("mark_slots", label("mark_slots"), true).tooltip(tip("mark_slots")),
        SettingSpec::range("sync_seconds", label("sync_seconds"), 2.0, 120.0, 1.0, 5.0).tooltip(tip("sync_seconds")),
        SettingSpec::toggle("sync_ender", label("sync_ender"), true).tooltip(tip("sync_ender")),
    ];
    all.extend(style::settings());
    all.extend(path::settings());
    all
}

/// A folder name from a world or server name, with a hash so two alike don't share one.
fn folder_name(name: &str) -> String {
    let clean: String =
        name.chars().take(48).map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let hash = name.bytes().fold(0x811C_9DC5_u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x0100_0193));
    format!("{clean}_{hash:08x}")
}

fn uuid_text(n: u128) -> String {
    let h = format!("{n:032x}");
    format!("{}-{}-{}-{}-{}", &h[..8], &h[8..12], &h[12..16], &h[16..20], &h[20..])
}

fn ender_key(uuid: &str) -> String {
    format!("chesttracker:ender_chest/{uuid}")
}

pub(crate) fn is_ender(key: &str) -> bool {
    key.starts_with("chesttracker:ender_chest")
}

fn center(pos: Pos, others: &[Pos]) -> [f64; 3] {
    let n = others.len() as f64 + 1.0;
    std::array::from_fn(|i| (f64::from(pos[i]) + others.iter().map(|p| f64::from(p[i])).sum::<f64>()) / n + 0.5)
}

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    (0..3).map(|i| (a[i] - b[i]).powi(2)).sum::<f64>().sqrt()
}

impl State {
    fn enter_world(&mut self, host: &dyn ClientHost, uuid: u128, name: String) {
        let Some(server) = host.client_session().client_server() else { return };
        let (world, id) = match (&server.save_folder, &server.address, &server.name) {
            (Some(name), _, _) if server.integrated_local => (format!("sp/{}", folder_name(name)), None),
            (_, Some(address), _) => (format!("mp/{}", folder_name(address)), Some(sync::server_id(address))),
            (_, _, Some(name)) => (format!("sp/{}", folder_name(name)), None),
            _ => return,
        };
        if !self.sync.loaded {
            self.sync.loaded = true;
            if let Some(config) = read_file(host, "sync.json").ok().flatten().and_then(|b| SyncConfig::load(&b)) {
                self.sync.config = config;
            }
        }
        self.locked = false;
        self.bank = match read_file(host, &format!("{world}/bank.json")) {
            Ok(None) => Bank::default(),
            Ok(Some(bytes)) => Bank::load(&bytes).unwrap_or_else(|| {
                self.locked = true;
                Bank::default()
            }),
            Err(_) => {
                self.locked = true;
                Bank::default()
            }
        };
        if self.locked {
            self.said.push(told(say("Could not read what is saved for this server; nothing will be saved this session, not to overwrite it")));
        }
        self.me = Identity { uuid: uuid_text(uuid), name, server_id: String::new(), mc: host.game_version().to_string() };
        self.server_id = id;
        self.world = Some(world);
        self.index.clear();
        self.sync.greeted = false;
        self.sync.next = 0;
        self.sync.failures = 0;
        self.sync.told.clear();
        self.sync.status.clear();
    }

    pub(crate) fn sync_id(&self) -> Option<String> {
        let typed = self.world.as_ref().and_then(|w| self.sync.config.ids.get(w)).filter(|s| !s.is_empty());
        self.server_id.as_ref().map(|id| typed.unwrap_or(id).clone())
    }

    fn leave_world(&mut self, host: &dyn ClientHost) {
        if self.world.is_none() {
            return;
        }
        self.save(host);
        self.world = None;
        self.server_id = None;
        self.dim.clear();
        self.bank = Bank::default();
        self.index.clear();
        self.active = None;
        self.forget_level();
    }

    fn forget_level(&mut self) {
        self.menu = None;
        self.open = None;
        self.clicked = None;
        self.placing = None;
        self.confirmed.clear();
        self.missing.clear();
        self.cursor = None;
        self.trails.clear();
    }

    fn save(&mut self, host: &dyn ClientHost) {
        let Some(world) = &self.world else { return };
        if self.locked || !self.bank.unsaved {
            return;
        }
        self.saved_at = self.now;
        match write_file(host, &format!("{world}/bank.json"), &self.bank.save()) {
            Ok(()) => self.bank.unsaved = false,
            Err(e) => self.said.push(told(&with("Could not save: {}", &[&e]))),
        }
    }

    // ---- what the player sees ------------------------------------------------------------

    fn watch_menu(&mut self, host: &dyn ClientHost, level: LevelRef, menu: Option<MenuRef>) {
        if menu != self.menu {
            // Whatever comes next, that one is closed. With no screen open the game says the menu
            // is the inventory but not its slots, so this can't wait for them.
            self.menu = None;
            self.open = None;
            let Some(m) = menu else { return };
            let (Some(kinds), Some(slots)) = (m.slot_kinds(host), m.slot_count(host)) else { return };
            self.menu = menu;
            if world::is_inventory(&kinds) {
                return;
            }
            let clicked = self.clicked.take().filter(|c| self.now.saturating_sub(c.1) < CLICK_MS).map(|c| c.0);
            let title = host.screen_title();
            let ender_title = title.is_some() && title == host.translate("container.enderchest");
            let at = match clicked {
                // Looked at again: its other half may have come or gone since the click.
                Some(c) => world::container_at(host, level, c.pos).unwrap_or(c),
                // `/ec` opens it with no click.
                None if ender_title => {
                    world::Container { block: "minecraft:ender_chest".into(), pos: [0; 3], others: vec![], first: None, size: 27 }
                }
                None => return,
            };
            if !world::fits(slots, at.size, &at.block) {
                return;
            }
            let ender = at.block.ends_with("ender_chest");
            let at = if ender { world::Container { pos: [0; 3], ..at } } else { at };
            let key = if ender { ender_key(&self.me.uuid) } else { self.dim.clone() };
            let name = title.filter(|t| !ender && !is_default_title(host, t)).map(Value::String);
            let count = if ender { slots - 36 } else { at.size };
            self.open = Some(Open { menu: m, key, at, name, count, ticks: 0, seen: None, marked: vec![], marked_for: None });
        }
        self.read_open(host);
    }

    /// Takes in the open container's contents as they are now, so what is taken out of it is
    /// forgotten the moment it leaves.
    fn read_open(&mut self, host: &dyn ClientHost) {
        let Some(open) = &mut self.open else { return };
        open.ticks += 1;
        let Some(stacks) = world::read_slots(host, open.menu, open.count) else { return };
        // The menu opens empty; its contents come in a packet of their own.
        let ready = CONTENT.load(Ordering::Relaxed) || stacks.iter().any(Option::is_some) || open.ticks > 40;
        if !ready {
            return;
        }
        if open.seen.as_ref() != Some(&stacks) {
            open.marked_for = None;
            let rec = Record {
                items: world::portable(host, &stacks),
                by: self.me.uuid.clone(),
                block: Some(open.at.block.clone()),
                others: open.at.others.clone(),
                first: open.at.first,
                name: open.name.clone(),
                ..Record::default()
            };
            let now = time::now();
            // A single chest that is now half of a double one: its old record goes.
            for p in &open.at.others {
                self.bank.remove(&open.key, *p, &now);
            }
            self.bank.observe(&open.key, open.at.pos, rec, &now);
            open.seen = Some(stacks);
        }
        let search = self.active.as_ref().map(|a| a.search.clone());
        if open.marked_for != search {
            open.marked.clear();
            if let (Some(search), Some(seen)) = (&search, &open.seen) {
                for v in world::portable(host, seen) {
                    if let (Some(nested), Some(slot)) = (self.index.stack_matches(host, &v, search), v["slot"].as_u64()) {
                        open.marked.push((slot as usize, nested));
                    }
                }
            }
            open.marked_for = search;
        }
    }

    /// A shulker box put down brings its contents to its new place.
    fn watch_placing(&mut self, host: &dyn ClientHost, level: LevelRef) {
        let Some(p) = &self.placing else { return };
        if self.now > p.until {
            self.placing = None;
            return;
        }
        let there = p.at.iter().find_map(|at| Some((*at, world::block_id(host, level, *at).filter(|b| b.ends_with("shulker_box"))?)));
        if let Some((at, block)) = there
            && let Some(p) = self.placing.take()
        {
            let rec = Record { items: p.items, by: self.me.uuid.clone(), block: Some(block), name: p.name, ..Record::default() };
            self.bank.observe(&self.dim, at, rec, &time::now());
        }
    }

    /// Looks at some of the remembered places near enough to be loaded: a container whose block
    /// is gone is forgotten.
    fn watch_blocks(&mut self, host: &dyn ClientHost, level: LevelRef) {
        let Some(places) = self.bank.keys.get(&self.dim) else { return };
        let from = self.cursor.map_or(Bound::Unbounded, Bound::Excluded);
        let mut gone = Vec::new();
        let mut last = None;
        for (pos, rec) in places.range((from, Bound::Unbounded)).take(CHECKS) {
            last = Some(*pos);
            let mut broken = None;
            let mut known = false;
            for p in rec.blocks(*pos) {
                // Not loaded: nothing to tell.
                let Some(block) = world::block_id(host, level, p) else { continue };
                known = true;
                let fine = match &rec.block {
                    _ if !rec.others.is_empty() => world::is_chest(&block),
                    // Copper chests age and shulkers don't change: the same size will do.
                    Some(was) => world::size_of(&block, false) == world::size_of(was, false),
                    None => world::size_of(&block, false).is_some(),
                };
                if !fine {
                    broken = Some(p);
                    break;
                }
            }
            match broken {
                Some(p) => {
                    let since = self.missing.entry(*pos).or_insert((p, self.now)).1;
                    if self.now.saturating_sub(since) > GONE_MS {
                        gone.push((*pos, p));
                    }
                }
                None if known => {
                    self.missing.remove(pos);
                    self.confirmed.insert(*pos);
                }
                None => {
                    self.missing.remove(pos);
                }
            }
        }
        // The end of the list: from the start again next time.
        self.cursor = last;
        // Another world of the same server can carry this dimension's name (a lobby). There none
        // of the containers are where they should be, and nothing must be forgotten: only one
        // seen standing before, or a few missing among many that do stand, are really gone.
        let trusted = self.confirmed.len() > self.missing.len();
        let now = time::now();
        for (pos, block) in gone {
            if trusted || self.confirmed.contains(&pos) {
                self.bank.broken(&self.dim, pos, block, &now);
                self.missing.remove(&pos);
                self.confirmed.remove(&pos);
            }
        }
    }

    // ---- searching -----------------------------------------------------------------------

    /// Clears the marks once their time is over: the time set now, also for a search made before.
    fn expire(&mut self, host: &dyn ClientHost) {
        let seconds = host.setting_f64("highlight_seconds").unwrap_or(60.0).clamp(5.0, 600.0);
        if self.active.as_ref().is_some_and(|a| self.now.saturating_sub(a.since) as f64 >= seconds * 1000.0) {
            self.active = None;
        }
    }

    pub(crate) fn start_search(&mut self, host: &dyn ClientHost, search: Search, label: String) {
        // Everything changed is taken in first, so the answer is whole.
        self.index.step(host, &self.bank, u64::MAX);
        self.active = Some(Active { search, label, since: host.millis(), hits: vec![], version: None });
        self.refresh_hits();
        let Some(active) = &self.active else { return };
        let far = active.hits.iter().filter(|h| !self.in_radius(&h.key, h.pos)).count();
        let hits: Vec<&Hit> = active.hits.iter().filter(|h| self.in_radius(&h.key, h.pos)).collect();
        let here: Vec<f64> = hits.iter().filter(|h| h.key == self.dim).map(|h| distance(self.pos, center(h.pos, &[]))).collect();
        let ender = hits.iter().filter(|h| is_ender(&h.key)).count();
        let elsewhere = hits.len() - here.len() - ender;
        let mut line = format!("[Chest Tracker] {}: ", active.label);
        match here.iter().copied().reduce(f64::min) {
            Some(d) if here.len() == 1 => line += &with("1 container marked, {} m away", &[&d.round()]),
            Some(d) => line += &with("{} containers marked, the nearest {} m away", &[&here.len(), &d.round()]),
            None if self.radius > 0.0 => line += &with("no container within {} m", &[&self.radius.round()]),
            None => line += say("no container in this dimension"),
        }
        if far > 0 {
            line += &with("; {} beyond the {} m chosen", &[&far, &self.radius.round()]);
        }
        if elsewhere > 0 {
            line += &with("; {} in other dimensions", &[&elsewhere]);
        }
        if ender > 0 {
            line += say("; also in an ender chest");
        }
        self.said.push(line);
    }

    /// Whether the distance slider lets a container show. An ender chest is everywhere; one in
    /// another dimension is never near.
    pub(crate) fn in_radius(&self, key: &str, pos: Pos) -> bool {
        if self.radius <= 0.0 || is_ender(key) {
            return true;
        }
        let others = self.bank.get(key, pos).map_or(&[] as &[Pos], |r| &r.others);
        key == self.dim && distance(self.pos, center(pos, others)) <= self.radius
    }

    /// The matching containers as they are now: one emptied of the item stops being marked.
    fn refresh_hits(&mut self) {
        let Some(active) = &mut self.active else { return };
        if active.version != Some(self.index.version) {
            active.hits = self.index.hits(&active.search);
            active.version = Some(self.index.version);
        }
    }

    /// The containers to mark: here, still standing, the nearest first.
    fn marked(&self) -> Vec<(&Hit, &Record, [f64; 3], f64)> {
        let Some(active) = &self.active else { return Vec::new() };
        let mut out: Vec<_> = active
            .hits
            .iter()
            .filter(|h| h.key == self.dim && !self.missing.contains_key(&h.pos) && self.in_radius(&h.key, h.pos))
            .filter_map(|h| {
                let rec = self.bank.get(&h.key, h.pos)?;
                let c = center(h.pos, &rec.others);
                Some((h, rec, c, distance(self.pos, c)))
            })
            .collect();
        out.sort_by(|a, b| a.3.total_cmp(&b.3));
        out.truncate(SHOWN);
        out
    }

    /// Looks for the ways to the nearest containers marked, when they are asked for.
    fn watch_trails(&mut self, host: &dyn ClientHost, level: LevelRef) {
        if self.active.is_none() || !host.setting_bool("path").unwrap_or(false) {
            self.trails.clear();
            return;
        }
        let count = host.setting_f64("path_count").unwrap_or(1.0).clamp(1.0, 5.0) as usize;
        let mut near: Vec<(f64, Vec<Pos>)> = self
            .marked()
            .into_iter()
            .map(|(hit, rec, _, d)| (if self.trails.leads_to(hit.pos) { d * 0.8 } else { d }, rec.blocks(hit.pos).collect()))
            .collect();
        near.sort_by(|a, b| a.0.total_cmp(&b.0));
        let targets: Vec<Vec<Pos>> = near.into_iter().take(count).map(|t| t.1).collect();
        self.trails.step(host, level, self.pos, self.now, &targets);
    }

    // ---- syncing -------------------------------------------------------------------------

    pub(crate) fn set_sync(&mut self, host: &dyn ClientHost, config: SyncConfig) {
        self.sync.config = config;
        self.sync.next = 0;
        self.sync.failures = 0;
        self.sync.greeted = false;
        self.sync.told.clear();
        self.sync.status = say("connecting...").into();
        self.sync.good = false;
        if let Err(e) = write_file(host, "sync.json", &self.sync.config.save()) {
            self.sync.status = with("could not save the settings: {}", &[&e]);
        }
    }

    fn sync_tick(&mut self, host: &dyn ClientHost) {
        let url = sync::base_url(&self.sync.config.url);
        if let Some(reply) = self.sync.worker.poll() {
            // An answer about another server, or from an address since changed, says nothing here.
            if self.sync_id().as_deref() == Some(&reply.server_id) && url.as_deref() == Some(&reply.url) && self.sync.config.enabled {
                self.take_reply(host, reply.outcome);
            }
        }
        if !self.sync.config.enabled || self.sync.worker.busy || self.locked {
            return;
        }
        let Some(id) = self.sync_id() else { return };
        let Some(url) = url else {
            self.sync.status = say("the URL is not valid").into();
            return;
        };
        let every = (host.setting_f64("sync_seconds").unwrap_or(5.0).clamp(2.0, 120.0) * 1000.0) as u64;
        // What changed here goes out within two seconds; else the usual pace.
        if self.now < self.sync.next {
            let soon = self.sync.failures == 0 && !self.bank.pending.is_empty() && self.now + every.saturating_sub(2000) >= self.sync.next;
            if !soon {
                return;
            }
        }
        if self.bank.sync_url != url {
            // Another sync server: it gets everything known here.
            self.bank.sync_url = url.clone();
            self.bank.send_all();
        }
        let ender = host.setting_bool("sync_ender").unwrap_or(true);
        let me = Identity { server_id: id, ..self.me.clone() };
        let changes = self
            .bank
            .pending
            .iter()
            // Only the player's own ender chest is the player's to tell about.
            .filter(|((key, _), _)| !is_ender(key) || (ender && *key == ender_key(&me.uuid)))
            .take(1000)
            .filter_map(|(place, what)| sync::change(&self.bank, place, what, &me))
            .collect();
        self.sync.next = self.now + every;
        self.sync.worker.send(Job {
            url,
            token: self.sync.config.token.clone(),
            me,
            generation: self.bank.generation,
            revision: self.bank.revision,
            handshake: !self.sync.greeted,
            changes,
            // Coarse, so walking around doesn't make the server send everything again.
            at: self.pos.map(|v| (v / 128.0).floor() as i32 * 128),
            dim: self.dim.clone(),
        });
    }

    fn take_reply(&mut self, host: &dyn ClientHost, outcome: Outcome) {
        match outcome {
            Outcome::Done(done) => {
                let first = !self.sync.greeted;
                self.sync.greeted = true;
                self.sync.failures = 0;
                self.sync.told.clear();
                if self.bank.generation != Some(done.generation) || self.bank.revision != done.revision {
                    self.bank.generation = Some(done.generation);
                    self.bank.revision = done.revision;
                    self.bank.unsaved = true;
                }
                self.bank.owners.extend(done.owners);
                self.bank.sent(&done.sent);
                for (key, pos, rec) in done.records {
                    self.bank.merge(&key, pos, rec);
                }
                for (key, pos, at) in done.gone {
                    self.bank.merge_delete(&key, pos, &at);
                }
                self.sync.good = true;
                self.sync.status = with("synced ({} containers on the server)", &[&done.containers]);
                if done.refused > 0 {
                    self.sync.status += &with("; it refused {}", &[&done.refused]);
                }
                if first {
                    self.said.push(told(&with("Sync connected: {} containers on the server", &[&done.containers])));
                }
            }
            Outcome::Generation(now) => {
                self.sync.greeted = false;
                self.sync.next = self.now;
                if self.bank.generation.is_some_and(|g| now > g) {
                    // The admin wiped the shared data: the rule is to start over with it. A copy
                    // of what was here stays next to the bank.
                    if let Some(world) = &self.world {
                        let kept = write_file(host, &format!("{world}/bank-before-wipe.json"), &self.bank.save()).is_ok();
                        if !kept {
                            self.fail(say("the server was wiped, but a copy of what is yours could not be saved"), 300_000);
                            return;
                        }
                    }
                    self.bank.clear();
                    self.bank.generation = Some(now);
                    self.said.push(told(say("The sync server was wiped: starting over (a copy is in bank-before-wipe.json)")));
                } else {
                    // A server set up anew counts from the start: it gets everything.
                    self.bank.send_all();
                }
            }
            Outcome::Unreachable(why) => {
                self.sync.failures = (self.sync.failures + 1).min(5);
                let wait = (5000_u64 << (self.sync.failures - 1)).min(60_000);
                self.fail(&with("no connection: {}", &[&why]), wait);
            }
            Outcome::Refused(why) => {
                let hint = if why.contains("serverId") {
                    with(" (this server is \"{}\"; change it on the menu's Sync page)", &[&self.sync_id().unwrap_or_default()])
                } else {
                    String::new()
                };
                self.sync.failures = 1;
                self.fail(&(with("the server refused: {}", &[&why]) + &hint), 300_000);
            }
        }
    }

    fn fail(&mut self, why: &str, wait: u64) {
        self.sync.greeted = false;
        self.sync.good = false;
        self.sync.next = self.now + wait;
        self.sync.status = why.to_string();
        if self.sync.told != why {
            self.sync.told = why.to_string();
            self.said.push(format!("[Chest Tracker] Sync: {why}"));
        }
    }
}

/// A line of the mod's for the chat.
fn told(text: &str) -> String {
    format!("[Chest Tracker] {text}")
}

/// The titles menus have when nobody named the block.
fn is_default_title(host: &dyn ClientHost, title: &str) -> bool {
    [
        "chest", "chestDouble", "enderchest", "barrel", "shulkerBox", "hopper", "dispenser", "dropper", "crafter", "furnace",
        "blast_furnace", "smoker", "brewing",
    ]
    .iter()
    .any(|k| host.translate(&format!("container.{k}")).as_deref() == Some(title))
}

fn read_file(host: &dyn ClientHost, path: &str) -> Result<Option<Vec<u8>>, String> {
    let path = ConfigPath::new(path).map_err(|e| format!("{e:?}"))?;
    match host.data_files().read(&path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(ConfigFileError::NotFound) => Ok(None),
        Err(e) => Err(e.to_string()),
    }
}

fn write_file(host: &dyn ClientHost, path: &str, bytes: &[u8]) -> Result<(), String> {
    let path = ConfigPath::new(path).map_err(|e| format!("{e:?}"))?;
    host.data_files().write(&path, bytes).map_err(|e| e.to_string())
}

/// The open menu's contents came from the server. Outside the state: packets arrive while other
/// hooks may hold it.
static CONTENT: AtomicBool = AtomicBool::new(false);

/// The mod's page in Options > Mods was opened (`mixins/page_hook.rs`).
static PAGE_ASKED: AtomicBool = AtomicBool::new(false);

/// Called from the game's code when that page opens in a world.
pub fn page_asked() {
    PAGE_ASKED.store(true, Ordering::Relaxed);
}

#[derive(Default)]
struct ChestTracker {
    // Taken with `try_lock`: a host call can fire another of this mod's hooks, which then steps
    // aside instead of waiting for itself.
    state: Mutex<State>,
}

#[mod_api::horizon_mod]
impl Hooks for ChestTracker {
    fn register(&self, r: &mut dyn Registrar, _: &RegistrationContext) {
        for (id, key) in [(KEY_OPEN, "key.keyboard.k"), (KEY_CLEAR, "key.keyboard.unknown")] {
            r.register_key_mapping(KeyRegistration::new(id, key).label(&format!("key.{ID}.{id}")).context(KeyConflictContext::InGame));
        }
        for setting in settings() {
            let _ = r.register_setting(setting);
        }
    }

    fn client_packet(&self, _: &mut dyn ClientHost, event: &mut ClientPacketEvent<'_>) {
        match event.packet.id.to_string().as_str() {
            "minecraft:open_screen" => CONTENT.store(false, Ordering::Relaxed),
            "minecraft:container_set_content" => CONTENT.store(true, Ordering::Relaxed),
            _ => {}
        }
    }

    fn right_click_block(&self, host: HostSide<'_>, event: &mut RightClickBlockEvent<'_>) -> Flow {
        let HostSide::Client(host) = host else { return Flow::Continue };
        let Ok(mut st) = self.state.try_lock() else { return Flow::Continue };
        let click = &event.click;
        let Some(level) = host.level(&st.dim) else { return Flow::Continue };
        let now = host.millis();
        if click.hand == Hand::Main {
            st.clicked = world::container_at(host, level, click.pos).map(|c| (c, now));
        }
        let Some(value) = click.stack.and_then(|s| item::portable(0, &s.to_nbt(host)?)) else { return Flow::Continue };
        let items = item::placed_contents(&value);
        if !items.is_empty() && value["id"].as_str().is_some_and(|id| id.ends_with("shulker_box")) {
            // In place of the block clicked (grass, snow) or against it.
            let next = std::array::from_fn(|i| click.pos[i] + click.hit.face[i]);
            let free = |p: &Pos| world::block_id(host, level, *p).is_some_and(|b| !b.ends_with("shulker_box"));
            let at = [click.pos, next].into_iter().filter(free).collect();
            let name = value["components"]["minecraft:custom_name"].get("value").cloned();
            st.placing = Some(Placing { at, items, name, until: now + CLICK_MS });
        }
        Flow::Continue
    }

    fn client_tick_post(&self, host: &mut dyn ClientHost, _: &mut ClientTickPostEvent) {
        let Ok(mut guard) = self.state.try_lock() else { return };
        let st = &mut *guard;
        st.now = host.millis();
        words::follow(host);
        let local = if host.on(ID) { host.local_player() } else { None };
        let Some(player) = local else {
            st.leave_world(host);
            return;
        };
        let entity = player.entity();
        let Some(pos) = entity.position(host) else { return };
        if st.world.is_none() {
            let name = entity.name(host).unwrap_or_default();
            st.enter_world(host, player.uuid(), name);
            if st.world.is_none() {
                return;
            }
        }
        st.pos = pos;
        let dim = host.dimension().to_string();
        let level = host.level(&dim);
        // A proxy can move the player to another world with the same dimension name: it is
        // another level, and nothing seen in the last one counts there.
        if dim != st.dim || level != st.level {
            st.dim = dim;
            st.forget_level();
            st.level = level;
        }
        if let Some(level) = level
            && host.setting_bool("remember").unwrap_or(true)
        {
            st.watch_menu(host, level, player.container_menu(host));
            st.watch_placing(host, level);
            st.watch_blocks(host, level);
        }
        st.index.step(host, &st.bank, host.millis() + INDEX_MS);
        st.expire(host);
        st.refresh_hits();
        if let Some(level) = level {
            st.watch_trails(host, level);
        }
        st.sync_tick(host);

        // A big bank is written less often: it is written whole.
        let wait = if st.bank.count() < 500 { 2_000 } else { 15_000 };
        if st.bank.unsaved && st.now.saturating_sub(st.saved_at) > wait {
            st.save(host);
        }

        st.radius = host.setting_f64("distance").unwrap_or(0.0).clamp(0.0, RADIUS_MAX);
        if PAGE_ASKED.swap(false, Ordering::Relaxed) {
            st.menu_wanted = true;
        }
        if st.menu_wanted && host.mod_screen_open(ID) {
            st.menu_wanted = false;
            st.open_menu(host);
        }

        if st.screens.close {
            st.screens.close = false;
            host.mod_screen_close(ID);
        }
        while host.consume_click(ID, KEY_CLEAR) {
            st.active = None;
        }
        if host.consume_click(ID, KEY_OPEN) && host.mod_screen().is_none() {
            st.open_menu(host);
            host.mod_screen_open(ID);
        }
        for line in std::mem::take(&mut st.said) {
            let _ = host.chat_line(Text::literal(line));
        }
    }

    fn submit_custom_geometry(&self, host: &dyn ClientHost, event: &mut SubmitCustomGeometryEvent<'_>) {
        let Ok(st) = self.state.try_lock() else { return };
        if st.active.is_none() || !host.on(ID) {
            return;
        }
        let boxes: Vec<style::Target> = st
            .marked()
            .into_iter()
            .map(|(hit, rec, _, _)| {
                let (lo, hi) = bounds(hit.pos, &rec.others);
                (lo, hi, hit.nested)
            })
            .collect();
        let style = style::Style::read(host);
        // On their own, so that whatever happens to one batch the other is drawn.
        let (lines, quads) = st.trails.draw(st.pos, event.view.camera, &style, host.setting_choice("path_style") == Some(1));
        let _ = event.draw.quads(&quads);
        let _ = event.draw.lines(&lines);
        let (lines, quads) = style.draw(&boxes);
        let _ = event.draw.quads(&quads);
        let _ = event.draw.lines(&lines);
    }

    fn render_gui_post(&self, host: &dyn ClientHost, event: &mut RenderGuiPostEvent<'_>) {
        let Ok(st) = self.state.try_lock() else { return };
        if st.active.is_none() || !host.on(ID) || host.hud_mode() != mod_api::HudMode::AllVisible {
            return;
        }
        let style = style::Style::read(host);
        let coords = host.setting_bool("show_coords").unwrap_or(false);
        let [w, h] = event.draw.size();
        // The far ones first, so the near ones are on top.
        for (hit, rec, c, d) in st.marked().into_iter().take(40).rev() {
            let Some([x, y, _]) = host.project([c[0], c[1] + 0.8, c[2]]) else { continue };
            if x.abs() > 1.0 || y.abs() > 1.0 {
                continue;
            }
            let mut text = format!("{} · {d:.0} m", ui::short(hit.count));
            if hit.nested {
                text += " (shulker)";
            }
            if let Some(n) = rec.name.as_ref().and_then(ui::name_text) {
                text = format!("{n}: {text}");
            }
            if coords {
                text += &format!(" · {} {} {}", hit.pos[0], hit.pos[1], hit.pos[2]);
            }
            let tw = event.draw.text_width(&text);
            let at = [((x + 1.0) / 2.0 * w - tw / 2.0).round(), ((1.0 - y) / 2.0 * h - 4.0).round()];
            event.draw.fill([at[0] - 2.0, at[1] - 1.0, tw + 4.0, 10.0], 0x80000000);
            event.draw.fill([at[0] - 2.0, at[1] + 9.0, tw + 4.0, 1.0], 0xFF00_0000 | style.color((c[0] + c[1] + c[2]) * 0.16, hit.nested));
            event.draw.text(&text, at, 0xFFFFFFFF, true);
        }
    }

    fn screen_render_post(&self, host: &dyn ClientHost, event: &mut ScreenRenderPostEvent<'_>) {
        let Ok(mut st) = self.state.try_lock() else { return };
        if host.mod_screen() == Some(ID) {
            st.draw_screen(host, event.draw, event.screen.mouse);
            return;
        }
        // In an open container, the slots with what is searched.
        let Some(open) = &st.open else { return };
        if open.marked.is_empty() || !host.setting_bool("mark_slots").unwrap_or(true) {
            return;
        }
        let Some(boxes) = open.menu.slot_boxes(host) else { return };
        let style = style::Style::read(host);
        for (slot, nested) in &open.marked {
            let Some(rect) = boxes.get(*slot).copied().flatten() else { continue };
            for (r, color) in style.slot(rect, *nested) {
                event.draw.fill(r, color);
            }
        }
    }

    fn screen_mouse_button_pressed_pre(&self, host: &dyn ClientHost, event: &mut ScreenMouseButtonPressedPreEvent<'_>) -> Flow {
        let (at, button, mods) = (event.screen.mouse, event.button, event.modifiers);
        self.on_screen(host, |st| st.press(host, at, button, mods))
    }

    fn screen_mouse_button_released_pre(&self, host: &dyn ClientHost, event: &mut ScreenMouseButtonReleasedPreEvent<'_>) -> Flow {
        let button = event.button;
        self.on_screen(host, |st| st.release(button))
    }

    fn screen_mouse_dragged_pre(&self, host: &dyn ClientHost, event: &mut ScreenMouseDraggedPreEvent<'_>) -> Flow {
        let at = event.screen.mouse;
        self.on_screen(host, |st| st.drag(host, at))
    }

    fn screen_mouse_scrolled_pre(&self, host: &dyn ClientHost, event: &mut ScreenMouseScrolledPreEvent<'_>) -> Flow {
        let by = event.scroll[1];
        self.on_screen(host, |st| st.scroll(by))
    }

    fn screen_key_pressed_pre(&self, host: &dyn ClientHost, event: &mut ScreenKeyPressedPreEvent<'_>) -> Flow {
        self.on_screen(host, |st| st.key(host, event.key, event.modifiers))
    }

    fn screen_char_typed_pre(&self, host: &dyn ClientHost, event: &mut ScreenCharTypedPreEvent<'_>) -> Flow {
        self.on_screen(host, |st| st.typed(host, event.c))
    }

    /// The last look at a container before its screen goes: a click right before closing counts.
    fn screen_closing(&self, host: &dyn ClientHost, _: &mut ScreenClosingEvent<'_>) {
        if let Ok(mut st) = self.state.try_lock() {
            st.read_open(host);
        }
    }

    fn register_client_commands(&self, _: &mut dyn ClientHost, event: &mut RegisterClientCommandsEvent<'_>) {
        for c in ["ct", "ct buscar <texto:text>", "ct limpiar", "ct estado", "ct sync"] {
            event.commands.push(Command::new(c));
        }
    }

    fn command(&self, host: &mut dyn ClientHost, event: &mut CommandEvent<'_>) -> Flow {
        let line = event.command.trim_start_matches('/').trim();
        let Some(args) = line.strip_prefix("ct").filter(|a| a.is_empty() || a.starts_with(' ')) else { return Flow::Continue };
        let Ok(mut st) = self.state.try_lock() else { return Flow::Cancel };
        if st.world.is_none() {
            return Flow::Cancel;
        }
        let (verb, rest) = args.trim().split_once(' ').unwrap_or((args.trim(), ""));
        match verb {
            "search" | "buscar" if !rest.trim().is_empty() => {
                st.start_search(host, Search::Words(item::query(rest)), rest.trim().to_string());
            }
            "clear" | "limpiar" => st.active = None,
            "status" | "estado" => {
                let line = told(&with(
                    "{} containers saved, {} changes to send. Sync: {}",
                    &[&st.bank.count(), &st.bank.pending.len(), &st.sync_line()],
                ));
                st.said.push(line);
            }
            "sync" => {
                st.sync.next = 0;
                st.sync.failures = 0;
                st.sync.told.clear();
                let line = format!("[Chest Tracker] Sync: {}", st.sync_line());
                st.said.push(line);
            }
            _ => st.said.push(told(say("/ct search <text> | clear | status | sync. The menu opens with K"))),
        }
        Flow::Cancel
    }

    fn client_level_unload(&self, host: &mut dyn ClientHost, _: &mut ClientLevelUnloadEvent<'_>) {
        if let Ok(mut st) = self.state.try_lock() {
            st.save(host);
            st.forget_level();
        }
    }

    fn client_player_logging_out(&self, host: &mut dyn ClientHost, _: &mut ClientPlayerLoggingOutEvent) {
        if let Ok(mut st) = self.state.try_lock() {
            st.leave_world(host);
        }
    }
}

impl ChestTracker {
    fn on_screen(&self, host: &dyn ClientHost, act: impl FnOnce(&mut State) -> bool) -> Flow {
        if host.mod_screen() != Some(ID) {
            return Flow::Continue;
        }
        let Ok(mut st) = self.state.try_lock() else { return Flow::Continue };
        if act(&mut st) { Flow::Cancel } else { Flow::Continue }
    }
}

/// The box around a container, a little bigger than its blocks.
fn bounds(pos: Pos, others: &[Pos]) -> ([f64; 3], [f64; 3]) {
    let all = || std::iter::once(&pos).chain(others);
    (
        std::array::from_fn(|i| f64::from(all().map(|p| p[i]).min().unwrap_or(0)) - 0.01),
        std::array::from_fn(|i| f64::from(all().map(|p| p[i]).max().unwrap_or(0)) + 1.01),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_setting_is_one_the_game_takes_and_has_words() {
        for lang in [include_str!("../assets/chesttracker/lang/en_us.json"), include_str!("../assets/chesttracker/lang/es_ar.json")] {
            let v: Value = serde_json::from_str(lang).unwrap();
            for spec in settings() {
                assert!(v[&spec.label].is_string() && v[spec.tooltip.as_deref().unwrap_or("")].is_string(), "{}", spec.key);
                if let mod_api::SettingKind::Choice { options, .. } = &spec.kind {
                    assert!(options.iter().all(|o| v[o].is_string()), "{}", spec.key);
                }
            }
            assert!(v[format!("key.{ID}.{KEY_OPEN}")].is_string() && v[format!("key.{ID}.{KEY_CLEAR}")].is_string());
        }
        for s in settings() {
            assert!(s.check().is_ok(), "{:?}", s.check());
        }
    }

    #[test]
    fn names() {
        assert_eq!(uuid_text(0x0123_4567_89ab_cdef_0123_4567_89ab_cdef), "01234567-89ab-cdef-0123-456789abcdef");
        assert!(is_ender(&ender_key("x")));
        assert!(ConfigPath::new(&format!("mp/{}/bank.json", folder_name("mc.fabriccraft.net:25565"))).is_ok());
        assert!(ConfigPath::new(&format!("mp/{}/bank-before-wipe.json", folder_name("a"))).is_ok());
        assert!(ConfigPath::new("sync.json").is_ok());
    }

    #[test]
    fn a_double_chest_is_one_box() {
        let (lo, hi) = bounds([1, 2, 3], &[[2, 2, 3]]);
        assert!((hi[0] - lo[0] - 2.02).abs() < 1e-9 && (hi[2] - lo[2] - 1.02).abs() < 1e-9);
    }

    #[test]
    fn the_sync_config_keeps_everything() {
        let c = SyncConfig { enabled: true, url: "http://a.b".into(), token: "t\"k".into(), ids: [("w".to_string(), "x".to_string())].into() };
        assert!(SyncConfig::load(&c.save()) == Some(c));
    }
}
