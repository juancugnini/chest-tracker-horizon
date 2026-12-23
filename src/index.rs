//! What can be found and where: every kind of item with its searchable words, and what each
//! container holds, shulkers and bundles opened up. It is brought up to date a little each tick.
use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use mod_api::{ClientHost, ItemStack};
use serde_json::Value;

use crate::bank::{Bank, Place, Pos};
use crate::item;

pub struct Kind {
    pub stack: Option<ItemStack>,
    pub name: String,
    pub words: String,
    /// What a shulker box holds: slot, how many and which kind.
    pub contents: Vec<(usize, i64, Arc<str>)>,
}

pub struct Entry {
    pub kind: Arc<str>,
    pub count: i64,
    /// Inside a shulker box or bundle.
    pub nested: bool,
}

#[derive(Default)]
pub struct Index {
    kinds: HashMap<Arc<str>, Kind>,
    places: BTreeMap<Place, (String, Vec<Entry>)>,
    /// The bank's `changes` this is up to date with.
    done: Option<u64>,
    /// Goes up with every change here.
    pub version: u64,
}

/// What is being looked for.
#[derive(Clone, Debug, PartialEq)]
pub enum Search {
    Words(Vec<String>),
    Kind(Arc<str>),
}

/// A container with something that matches.
#[derive(Clone, Debug)]
pub struct Hit {
    pub key: String,
    pub pos: Pos,
    pub count: i64,
    /// All of it is inside shulkers.
    pub nested: bool,
}

/// One kind of item over all the containers looked at.
#[derive(Clone)]
pub struct Total {
    pub kind: Arc<str>,
    pub count: i64,
    pub containers: usize,
    pub nested: bool,
}

impl Index {
    pub fn clear(&mut self) {
        *self = Self { version: self.version + 1, ..Self::default() };
    }

    pub fn kind(&self, kind: &str) -> Option<&Kind> {
        self.kinds.get(kind)
    }

    fn learn(&mut self, host: &dyn ClientHost, value: &Value) -> Arc<str> {
        let id = item::kind(value);
        if let Some((k, _)) = self.kinds.get_key_value(id.as_str()) {
            return k.clone();
        }
        let stack = item::stack(host, value).and_then(|s| {
            let count = s.count();
            if count > 1 { ItemStack::shrink(s, count - 1) } else { Some(s) }
        });
        let name = match &stack {
            Some(s) => host.hover_name(s),
            None => value.get("id").and_then(Value::as_str).unwrap_or("?").to_string(),
        };
        let mut words = item::words(value, &name, &|k| host.translate(k));
        // A renamed item is still found by what it is.
        if let Some(s) = &stack {
            words.push(' ');
            words += &item::plain(&host.hover_name(&ItemStack::of(s.item())));
        }
        let contents = item::placed_contents(value)
            .iter()
            .map(|i| {
                let number = |key: &str| i.get(key).and_then(Value::as_i64);
                (number("slot").map_or(usize::MAX, |s| s as usize), number("count").unwrap_or(1), self.learn(host, i))
            })
            .collect();
        let k: Arc<str> = id.into();
        self.kinds.insert(k.clone(), Kind { stack, name, words, contents });
        k
    }

    fn entries(&mut self, host: &dyn ClientHost, items: &[Value]) -> Vec<Entry> {
        let mut flat = Vec::new();
        items.iter().for_each(|i| item::flatten(i, 1, false, &mut flat));
        let mut out: Vec<Entry> = Vec::new();
        for (value, count, nested) in flat {
            let kind = self.learn(host, &value);
            match out.iter_mut().find(|e| e.nested == nested && e.kind == kind) {
                Some(e) => e.count += count,
                None => out.push(Entry { kind, count, nested }),
            }
        }
        out
    }

    /// Takes in what changed in the bank, until `deadline` (`host.millis()`).
    pub fn step(&mut self, host: &dyn ClientHost, bank: &Bank, deadline: u64) {
        if self.done == Some(bank.changes) {
            return;
        }
        let before = self.places.len();
        self.places.retain(|(k, p), _| bank.get(k, *p).is_some());
        let mut changed = before != self.places.len();
        for (key, records) in &bank.keys {
            for (pos, rec) in records {
                let place = (key.clone(), *pos);
                if self.places.get(&place).is_some_and(|(at, _)| *at == rec.updated_at) {
                    continue;
                }
                if host.millis() > deadline {
                    self.version += 1;
                    return;
                }
                let entries = self.entries(host, &rec.items);
                self.places.insert(place, (rec.updated_at.clone(), entries));
                changed = true;
            }
        }
        self.done = Some(bank.changes);
        if changed {
            self.version += 1;
        }
    }

    fn found(&self, search: &Search, kind: &Arc<str>) -> bool {
        match search {
            Search::Kind(k) => k == kind,
            Search::Words(w) => self.kinds.get(kind).is_some_and(|k| item::matches(&k.words, w)),
        }
    }

    /// Which kinds match, looked at once each.
    fn kinds_found(&self, search: &Search) -> HashMap<&Arc<str>, bool> {
        self.kinds.keys().map(|k| (k, self.found(search, k))).collect()
    }

    pub fn hits(&self, search: &Search) -> Vec<Hit> {
        let kinds = self.kinds_found(search);
        let mut out = Vec::new();
        for ((key, pos), (_, entries)) in &self.places {
            let mut hit: Option<Hit> = None;
            for e in entries.iter().filter(|e| kinds.get(&e.kind) == Some(&true)) {
                let h = hit.get_or_insert(Hit { key: key.clone(), pos: *pos, count: 0, nested: true });
                h.count += e.count;
                h.nested &= e.nested;
            }
            out.extend(hit);
        }
        out
    }

    /// Whether the stack is what is looked for (`Some(false)`), or only something inside it, as in
    /// a shulker box (`Some(true)`).
    pub fn stack_matches(&mut self, host: &dyn ClientHost, value: &Value, search: &Search) -> Option<bool> {
        let entries = self.entries(host, std::slice::from_ref(value));
        entries.iter().filter(|e| self.found(search, &e.kind)).map(|e| e.nested).reduce(|a, b| a && b)
    }

    /// Every matching kind in the places `keep` accepts, the most plentiful first.
    pub fn totals(&self, search: &Search, keep: impl Fn(&str, Pos) -> bool) -> Vec<Total> {
        let kinds = self.kinds_found(search);
        let mut sums: HashMap<&Arc<str>, (i64, usize, bool)> = HashMap::new();
        for ((key, pos), (_, entries)) in &self.places {
            if !keep(key, *pos) {
                continue;
            }
            for (n, e) in entries.iter().enumerate().filter(|(_, e)| kinds.get(&e.kind) == Some(&true)) {
                let s = sums.entry(&e.kind).or_insert((0, 0, true));
                s.0 += e.count;
                s.1 += usize::from(!entries[..n].iter().any(|o| o.kind == e.kind));
                s.2 &= e.nested;
            }
        }
        let mut out: Vec<Total> =
            sums.into_iter().map(|(k, (count, containers, nested))| Total { kind: k.clone(), count, containers, nested }).collect();
        out.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.kind.cmp(&b.kind)));
        out
    }
}
