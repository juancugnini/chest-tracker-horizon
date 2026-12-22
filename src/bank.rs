//! What is remembered: one bank per server, with a key per dimension (and one per player's ender
//! chest), and in each key the containers by position. It also holds what still has to be sent to
//! the sync server.
use std::collections::BTreeMap;

use serde_json::{Map, Value, json};

pub type Pos = [i32; 3];

/// One container. `items` are in the sync protocol's portable form:
/// `{slot, id, count, components: {"ns:name": {"op": "set", "value": ..} | {"op": "remove"}}}`,
/// kept word for word, so a component this game doesn't know is passed on unharmed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Record {
    pub items: Vec<Value>,
    /// When it was seen (UTC, nine decimals, so text order is time order).
    pub updated_at: String,
    pub by: String,
    pub block: Option<String>,
    /// The other half of a double chest.
    pub others: Vec<Pos>,
    /// The half that holds slots 0..27 of a double chest, when known.
    pub first: Option<Pos>,
    /// A custom name, as a text component.
    pub name: Option<Value>,
    /// The Java mod's per-container override (its custom name), passed on untouched.
    pub overrides: Option<Value>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Pending {
    /// Send the record as it is now.
    Put,
    /// Tell the others it is gone, as of this time.
    Delete(String),
}

pub type Place = (String, Pos);

#[derive(Default, Debug)]
pub struct Bank {
    pub keys: BTreeMap<String, BTreeMap<Pos, Record>>,
    pub pending: BTreeMap<Place, Pending>,
    /// The sync server these belong to, and how far it was read.
    pub sync_url: String,
    pub generation: Option<i64>,
    pub revision: i64,
    /// Player names by UUID, as the sync server tells them.
    pub owners: BTreeMap<String, String>,
    /// Goes up with every change of the contents.
    pub changes: u64,
    /// Something changed since the last save.
    pub unsaved: bool,
}

pub fn pos_text(p: Pos) -> String {
    format!("{},{},{}", p[0], p[1], p[2])
}

pub fn parse_pos(s: &str) -> Option<Pos> {
    let mut it = s.split(',').map(|n| n.trim().parse::<i32>().ok());
    let p = [it.next()??, it.next()??, it.next()??];
    it.next().is_none().then_some(p)
}

/// `BlockPos.asLong`: the Java mod names a double chest by the half where this is lower.
pub fn as_long(p: Pos) -> i64 {
    ((i64::from(p[0]) & 0x3FF_FFFF) << 38) | ((i64::from(p[2]) & 0x3FF_FFFF) << 12) | (i64::from(p[1]) & 0xFFF)
}

/// Numbers compare by value, so `1` from here and `1.0` from Java are the same.
pub fn same(a: &Value, b: &Value) -> bool {
    match (a, b) {
        (Value::Number(x), Value::Number(y)) => x == y || x.as_f64() == y.as_f64(),
        (Value::Array(x), Value::Array(y)) => x.len() == y.len() && x.iter().zip(y).all(|(a, b)| same(a, b)),
        (Value::Object(x), Value::Object(y)) => x.len() == y.len() && x.iter().all(|(k, a)| y.get(k).is_some_and(|b| same(a, b))),
        _ => a == b,
    }
}

fn same_items(a: &[Value], b: &[Value]) -> bool {
    a.len() == b.len() && a.iter().zip(b).all(|(a, b)| same(a, b))
}

impl Record {
    fn save(&self) -> Value {
        let mut o = Map::new();
        o.insert("items".into(), Value::Array(self.items.clone()));
        o.insert("at".into(), json!(self.updated_at));
        o.insert("by".into(), json!(self.by));
        if let Some(b) = &self.block {
            o.insert("block".into(), json!(b));
        }
        if !self.others.is_empty() {
            o.insert("others".into(), self.others.iter().map(|p| json!(pos_text(*p))).collect());
        }
        if let Some(p) = self.first {
            o.insert("first".into(), json!(pos_text(p)));
        }
        if let Some(n) = &self.name {
            o.insert("name".into(), n.clone());
        }
        if let Some(n) = &self.overrides {
            o.insert("override".into(), n.clone());
        }
        Value::Object(o)
    }

    fn load(v: &Value) -> Option<Self> {
        Some(Self {
            items: v.get("items")?.as_array()?.clone(),
            updated_at: v.get("at")?.as_str()?.to_string(),
            by: v.get("by").and_then(Value::as_str).unwrap_or("").to_string(),
            block: v.get("block").and_then(Value::as_str).map(str::to_string),
            others: v.get("others").and_then(Value::as_array).into_iter().flatten().filter_map(|p| parse_pos(p.as_str()?)).collect(),
            first: v.get("first").and_then(Value::as_str).and_then(parse_pos),
            name: v.get("name").cloned(),
            overrides: v.get("override").cloned(),
        })
    }

    /// Every block it takes up.
    pub fn blocks(&self, pos: Pos) -> impl Iterator<Item = Pos> + '_ {
        std::iter::once(pos).chain(self.others.iter().copied())
    }
}

impl Bank {
    pub fn count(&self) -> usize {
        self.keys.values().map(BTreeMap::len).sum()
    }

    pub fn get(&self, key: &str, pos: Pos) -> Option<&Record> {
        self.keys.get(key)?.get(&pos)
    }

    fn touched(&mut self) {
        self.changes += 1;
        self.unsaved = true;
    }

    /// A time later than what is known of the place, so the newest look always wins even if
    /// another player's clock runs ahead.
    fn stamp(&self, key: &str, pos: Pos, now: &str) -> String {
        let known = self.get(key, pos).map(|r| r.updated_at.as_str());
        let gone = match self.pending.get(&(key.to_string(), pos)) {
            Some(Pending::Delete(at)) => Some(at.as_str()),
            _ => None,
        };
        match known.max(gone) {
            Some(last) if last >= now => crate::time::just_after(last),
            _ => now.to_string(),
        }
    }

    /// What the player just saw in a container. An empty one is forgotten, as the Java mod does.
    /// False when nothing changed.
    pub fn observe(&mut self, key: &str, pos: Pos, mut rec: Record, now: &str) -> bool {
        if rec.items.is_empty() {
            return self.remove(key, pos, now);
        }
        if let Some(old) = self.get(key, pos) {
            if same_items(&old.items, &rec.items) && old.others == rec.others && old.name == rec.name && old.block == rec.block {
                return false;
            }
            rec.overrides = old.overrides.clone();
        }
        rec.updated_at = self.stamp(key, pos, now);
        self.keys.entry(key.to_string()).or_default().insert(pos, rec);
        self.pending.insert((key.to_string(), pos), Pending::Put);
        self.touched();
        true
    }

    /// The container is gone or empty. False when it wasn't known.
    pub fn remove(&mut self, key: &str, pos: Pos, now: &str) -> bool {
        if self.get(key, pos).is_none() {
            return false;
        }
        let at = self.stamp(key, pos, now);
        self.drop_record(key, pos);
        self.pending.insert((key.to_string(), pos), Pending::Delete(at));
        self.touched();
        true
    }

    fn drop_record(&mut self, key: &str, pos: Pos) {
        if let Some(map) = self.keys.get_mut(key) {
            map.remove(&pos);
            if map.is_empty() {
                self.keys.remove(key);
            }
        }
    }

    /// `broken` was one of the blocks of the container at `pos`: a single one goes away, and of a
    /// double chest the other half stays with its own 27 slots.
    pub fn broken(&mut self, key: &str, pos: Pos, broken: Pos, now: &str) {
        let Some(rec) = self.get(key, pos).cloned() else { return };
        self.remove(key, pos, now);
        let (Some(rest), Some(first)) = (rec.blocks(pos).find(|p| *p != broken), rec.first) else { return };
        let from = if rest == first { 0 } else { 27 };
        let items = rec
            .items
            .iter()
            .filter_map(|i| {
                let slot = i.get("slot")?.as_i64()? - from;
                let mut i = i.clone();
                i["slot"] = json!(slot);
                (0..27).contains(&slot).then_some(i)
            })
            .collect();
        let half = Record { items, others: Vec::new(), first: None, overrides: None, ..rec };
        self.observe(key, rest, half, now);
    }

    /// A record from the sync server: kept when it is newer than what is known here.
    pub fn merge(&mut self, key: &str, pos: Pos, rec: Record) -> bool {
        let place = (key.to_string(), pos);
        if let Some(Pending::Delete(at)) = self.pending.get(&place)
            && *at >= rec.updated_at
        {
            return false;
        }
        if self.get(key, pos).is_some_and(|old| old.updated_at >= rec.updated_at) {
            return false;
        }
        self.pending.remove(&place);
        if rec.items.is_empty() {
            self.drop_record(key, pos);
        } else {
            self.keys.entry(key.to_string()).or_default().insert(pos, rec);
        }
        self.touched();
        true
    }

    /// Someone else saw the container gone at `at`: only something seen later survives.
    pub fn merge_delete(&mut self, key: &str, pos: Pos, at: &str) -> bool {
        if self.get(key, pos).is_none_or(|r| r.updated_at.as_str() > at) {
            return false;
        }
        self.drop_record(key, pos);
        self.pending.remove(&(key.to_string(), pos));
        self.touched();
        true
    }

    /// The sync server took these: they are done unless they changed meanwhile.
    pub fn sent(&mut self, sent: &[(Place, String)]) {
        for (place, at) in sent {
            let done = match self.pending.get(place) {
                Some(Pending::Delete(now)) => now == at,
                Some(Pending::Put) => self.get(&place.0, place.1).is_none_or(|r| r.updated_at == *at),
                None => false,
            };
            if done {
                self.pending.remove(place);
                self.unsaved = true;
            }
        }
    }

    /// Everything here is to be sent (again): a new sync server.
    pub fn send_all(&mut self) {
        let all: Vec<Place> = self.keys.iter().flat_map(|(k, m)| m.keys().map(move |p| (k.clone(), *p))).collect();
        self.pending = all.into_iter().map(|p| (p, Pending::Put)).collect();
        self.generation = None;
        self.revision = 0;
        self.unsaved = true;
    }

    pub fn clear(&mut self) {
        self.keys.clear();
        self.pending.clear();
        self.revision = 0;
        self.touched();
    }

    pub fn save(&self) -> Vec<u8> {
        let keys: Map<String, Value> = self
            .keys
            .iter()
            .map(|(k, m)| (k.clone(), Value::Object(m.iter().map(|(p, r)| (pos_text(*p), r.save())).collect())))
            .collect();
        let pending: Vec<Value> = self
            .pending
            .iter()
            .map(|((k, p), what)| match what {
                Pending::Put => json!([k, pos_text(*p)]),
                Pending::Delete(at) => json!([k, pos_text(*p), at]),
            })
            .collect();
        json!({
            "version": 1, "keys": keys, "pending": pending, "sync_url": self.sync_url,
            "generation": self.generation, "revision": self.revision, "owners": self.owners,
        })
        .to_string()
        .into_bytes()
    }

    pub fn load(bytes: &[u8]) -> Option<Self> {
        let v: Value = serde_json::from_slice(bytes).ok()?;
        let mut bank = Bank::default();
        for (key, places) in v.get("keys")?.as_object()? {
            for (pos, rec) in places.as_object()? {
                bank.keys.entry(key.clone()).or_default().insert(parse_pos(pos)?, Record::load(rec)?);
            }
        }
        for p in v.get("pending").and_then(Value::as_array).into_iter().flatten() {
            let (Some(key), Some(pos)) = (p.get(0).and_then(Value::as_str), p.get(1).and_then(Value::as_str).and_then(parse_pos)) else { continue };
            let what = p.get(2).and_then(Value::as_str).map_or(Pending::Put, |at| Pending::Delete(at.to_string()));
            bank.pending.insert((key.to_string(), pos), what);
        }
        bank.sync_url = v.get("sync_url").and_then(Value::as_str).unwrap_or("").to_string();
        bank.generation = v.get("generation").and_then(Value::as_i64);
        bank.revision = v.get("revision").and_then(Value::as_i64).unwrap_or(0);
        for (k, n) in v.get("owners").and_then(Value::as_object).into_iter().flatten() {
            bank.owners.insert(k.clone(), n.as_str().unwrap_or("").to_string());
        }
        Some(bank)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(n: u32) -> String {
        format!("2026-01-01T00:00:{n:02}.000000000Z")
    }

    fn rec(slots: &[(i64, &str, i64)]) -> Record {
        Record {
            items: slots.iter().map(|(s, id, c)| json!({"slot": s, "id": id, "count": c, "components": {}})).collect(),
            ..Record::default()
        }
    }

    const K: &str = "minecraft:overworld";

    #[test]
    fn taking_an_item_out_leaves_no_ghost() {
        let mut b = Bank::default();
        assert!(b.observe(K, [1, 2, 3], rec(&[(0, "minecraft:dirt", 5), (1, "minecraft:stone", 1)]), &at(1)));
        assert!(!b.observe(K, [1, 2, 3], rec(&[(0, "minecraft:dirt", 5), (1, "minecraft:stone", 1)]), &at(2)));
        assert!(b.observe(K, [1, 2, 3], rec(&[(1, "minecraft:stone", 1)]), &at(3)));
        assert_eq!(b.get(K, [1, 2, 3]).unwrap().items.len(), 1);
        assert!(b.observe(K, [1, 2, 3], rec(&[]), &at(4)));
        assert_eq!(b.count(), 0);
        assert_eq!(b.pending[&(K.to_string(), [1, 2, 3])], Pending::Delete(at(4)));
    }

    #[test]
    fn the_newest_look_wins() {
        let mut b = Bank::default();
        b.observe(K, [0, 0, 0], rec(&[(0, "minecraft:dirt", 1)]), &at(5));
        let mut old = rec(&[(0, "minecraft:stone", 1)]);
        old.updated_at = at(4);
        assert!(!b.merge(K, [0, 0, 0], old.clone()));
        old.updated_at = at(9);
        assert!(b.merge(K, [0, 0, 0], old.clone()));
        assert!(b.pending.is_empty());
        // Another clock runs ahead: what is seen here still counts as later.
        b.observe(K, [0, 0, 0], rec(&[(0, "minecraft:dirt", 2)]), &at(6));
        assert!(b.get(K, [0, 0, 0]).unwrap().updated_at > at(9));
        // Deleted here, not sent yet: an older record doesn't bring it back.
        b.remove(K, [0, 0, 0], &at(10));
        assert!(!b.merge(K, [0, 0, 0], old));
        assert_eq!(b.count(), 0);
    }

    #[test]
    fn a_tombstone_only_beats_what_was_seen_before() {
        let mut b = Bank::default();
        b.observe(K, [0, 0, 0], rec(&[(0, "minecraft:dirt", 1)]), &at(5));
        assert!(!b.merge_delete(K, [0, 0, 0], &at(4)));
        assert!(b.merge_delete(K, [0, 0, 0], &at(5)));
    }

    #[test]
    fn half_a_double_chest_stays() {
        let mut b = Bank::default();
        let mut r = rec(&[(3, "minecraft:dirt", 1), (30, "minecraft:stone", 1)]);
        r.others = vec![[1, 0, 0]];
        r.first = Some([1, 0, 0]);
        b.observe(K, [0, 0, 0], r, &at(1));
        b.broken(K, [0, 0, 0], [1, 0, 0], &at(2));
        let left = b.get(K, [0, 0, 0]).unwrap();
        assert_eq!(left.items, rec(&[(3, "minecraft:stone", 1)]).items);
        assert!(left.others.is_empty());
        b.broken(K, [0, 0, 0], [0, 0, 0], &at(3));
        assert_eq!(b.count(), 0);
    }

    #[test]
    fn sent_only_clears_what_was_sent() {
        let mut b = Bank::default();
        b.observe(K, [0, 0, 0], rec(&[(0, "minecraft:dirt", 1)]), &at(1));
        let sent = vec![((K.to_string(), [0, 0, 0]), at(1))];
        b.observe(K, [0, 0, 0], rec(&[(0, "minecraft:dirt", 2)]), &at(2));
        b.sent(&sent);
        assert_eq!(b.pending.len(), 1);
        b.sent(&[((K.to_string(), [0, 0, 0]), at(2))]);
        assert!(b.pending.is_empty());
    }

    #[test]
    fn saves_and_loads() {
        let mut b = Bank::default();
        let mut r = rec(&[(0, "minecraft:dirt", 1)]);
        r.others = vec![[-1, 70, 5]];
        r.name = Some(json!("Base"));
        b.observe(K, [-2, 70, 5], r, &at(1));
        b.observe(K, [9, 9, 9], rec(&[(0, "minecraft:dirt", 1)]), &at(1));
        b.remove(K, [9, 9, 9], &at(2));
        b.generation = Some(3);
        let c = Bank::load(&b.save()).unwrap();
        assert_eq!((&c.keys, &c.pending, c.generation), (&b.keys, &b.pending, Some(3)));
        assert!(Bank::load(b"nope").is_none());
    }

    #[test]
    fn double_chests_are_named_as_in_java() {
        // BlockPos.asLong is signed: a negative x sorts first.
        assert!(as_long([-1, 64, 0]) < as_long([0, 64, 0]));
        assert!(as_long([5, 64, 0]) < as_long([6, 64, 0]));
        // z is masked, not signed: -1 sorts after 0.
        assert!(as_long([5, 64, 0]) < as_long([5, 64, -1]));
    }
}
