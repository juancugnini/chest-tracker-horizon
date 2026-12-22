//! The CMSync v2 client: one round is a handshake (when needed), a push of what changed here and
//! a pull of what changed elsewhere. It runs on its own thread, so a slow server never holds the
//! game; the game side hands it a [`Job`] and picks up the [`Reply`] on a later tick.
use std::collections::BTreeMap;
use std::sync::mpsc::{Receiver, Sender, TryRecvError, channel};

use serde_json::{Map, Value, json};

use crate::words::say;
use crate::bank::{Bank, Pending, Place, Pos, Record, parse_pos, pos_text};

const PROTOCOL: u32 = 2;
/// Records in one push.
const BATCH: usize = 100;
/// And their most text: curl takes lines of up to 10 MiB.
const BATCH_TEXT: usize = 4 << 20;

#[derive(Clone, Debug, Default)]
pub struct Identity {
    pub uuid: String,
    pub name: String,
    pub server_id: String,
    pub mc: String,
}

/// One change to send: its place, its time and the protocol's JSON.
pub type Change = (Place, String, Value);

pub struct Job {
    pub url: String,
    pub token: String,
    pub me: Identity,
    pub generation: Option<i64>,
    pub revision: i64,
    /// Ask the server who it is first (the first round, or after a failure).
    pub handshake: bool,
    pub changes: Vec<Change>,
    pub at: Pos,
    pub dim: String,
}

#[derive(Debug, Default)]
pub struct Done {
    pub generation: i64,
    pub revision: i64,
    pub sent: Vec<(Place, String)>,
    /// Records the server refused as malformed; they are not sent again.
    pub refused: usize,
    pub records: Vec<(String, Pos, Record)>,
    pub gone: Vec<(String, Pos, String)>,
    pub owners: BTreeMap<String, String>,
    pub containers: i64,
}

#[derive(Debug)]
pub enum Outcome {
    Done(Done),
    /// The server's data was wiped or replaced since: its generation now.
    Generation(i64),
    /// No connection, or an answer that isn't one: try again soon.
    Unreachable(String),
    /// The server said no: trying again right away won't help.
    Refused(String),
}

pub struct Reply {
    pub url: String,
    pub server_id: String,
    pub outcome: Outcome,
}

/// The change that tells about `place` as the bank has it now.
pub fn change(bank: &Bank, place: &Place, what: &Pending, me: &Identity) -> Option<Change> {
    let (key, pos) = place;
    match what {
        Pending::Delete(at) => Some((
            place.clone(),
            at.clone(),
            json!({"key": key, "pos": pos_text(*pos), "deleted": true, "updatedAt": at, "updatedBy": me.uuid, "mcVersion": me.mc, "items": []}),
        )),
        Pending::Put => {
            let rec = bank.get(key, *pos)?;
            let items: Vec<Value> = rec.items.iter().map(|i| json!({"id": i["id"], "count": i["count"], "componentsDigest": "v1"})).collect();
            // What the Java mod reads besides the items; it takes those from `portable`.
            let mut memory = Map::new();
            memory.insert("items".into(), json!([]));
            memory.insert("realTimestamp".into(), json!(rec.updated_at));
            if let Some(n) = &rec.name {
                memory.insert("name".into(), n.clone());
            }
            if !rec.others.is_empty() {
                memory.insert("otherPositions".into(), rec.others.iter().map(|p| json!(pos_text(*p))).collect());
            }
            if let Some(b) = &rec.block {
                memory.insert("container".into(), json!(b));
            }
            let mut raw = json!({
                "v": 2, "mc": me.mc, "memory": memory,
                "portable": {"format": "cmsync.item", "version": 1, "items": rec.items},
            });
            if let Some(o) = &rec.overrides {
                raw["override"] = o.clone();
            }
            Some((
                place.clone(),
                rec.updated_at.clone(),
                json!({"key": key, "pos": pos_text(*pos), "deleted": false, "updatedAt": rec.updated_at, "updatedBy": me.uuid,
                    "mcVersion": me.mc, "items": items, "raw": raw}),
            ))
        }
    }
}

/// A record of a pull, or None for one that can't be read.
pub fn record(ch: &Value) -> Option<(String, Pos, Record)> {
    let key = ch.get("key")?.as_str()?.to_string();
    let pos = parse_pos(ch.get("pos")?.as_str()?)?;
    let raw = ch.get("raw");
    let portable = raw.and_then(|r| r.get("portable")?.get("items")?.as_array());
    let deleted = ch.get("deleted").and_then(Value::as_bool).unwrap_or(false);
    let items = match portable {
        _ if deleted => Vec::new(),
        Some(items) => items.iter().filter(|i| i.get("id").is_some_and(Value::is_string)).cloned().collect(),
        // An old sender: names and counts are all there is.
        None => ch
            .get("items")?
            .as_array()?
            .iter()
            .enumerate()
            .filter_map(|(n, i)| Some(json!({"slot": n, "id": i.get("id")?.as_str()?, "count": i.get("count")?, "components": {}})))
            .collect(),
    };
    let memory = raw.and_then(|r| r.get("memory"));
    let text = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);
    Some((
        key,
        pos,
        Record {
            items,
            updated_at: crate::time::canonical(ch.get("updatedAt")?.as_str()?)?,
            by: text(ch.get("updatedBy")).unwrap_or_default(),
            block: text(memory.and_then(|m| m.get("container"))),
            others: memory
                .and_then(|m| m.get("otherPositions")?.as_array())
                .into_iter()
                .flatten()
                .filter_map(|p| parse_pos(p.as_str()?))
                .collect(),
            first: None,
            name: memory.and_then(|m| m.get("name")).cloned(),
            overrides: raw.and_then(|r| r.get("override")).filter(|o| o.is_object()).cloned(),
        },
    ))
}

/// `host:port` counts as `http://host:port`; None for what can't be an address.
pub fn base_url(raw: &str) -> Option<String> {
    let s = raw.trim().trim_end_matches('/');
    let s = if s.contains("://") { s.to_string() } else { format!("http://{s}") };
    let host = s.strip_prefix("http://").or_else(|| s.strip_prefix("https://"))?;
    let name = host.split(['/', '?', '#']).next()?;
    (!name.is_empty() && !name.contains(['@', ' ']) && (name.contains(['.', '[']) || name.starts_with("localhost"))).then_some(s)
}

fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") })
        .collect()
}

struct Client<'a> {
    job: &'a Job,
}

enum Stop {
    Generation(i64),
    Unreachable(String),
    Refused(String),
    /// The body was refused as malformed (HTTP 422).
    Malformed(String),
}

impl Client<'_> {
    fn call(&self, path: &str, body: Option<&Value>) -> Result<Value, Stop> {
        let url = format!("{}{path}", self.job.url);
        let body = body.map(Value::to_string);
        let (code, bytes) = crate::http::call(&url, &self.job.token, body.as_deref()).map_err(Stop::Unreachable)?;
        let v: Value = serde_json::from_slice(&bytes).unwrap_or(Value::Null);
        let word = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let status = word("status").to_uppercase();
        match (code, status.as_str()) {
            (200..=299, "SYNCED") => Ok(v),
            (401 | 403, _) => Err(Stop::Refused(match word("reason") {
                r if r.is_empty() || r.contains("token") => say("wrong key").into(),
                r => r,
            })),
            (409, "STALE_GENERATION") => Err(Stop::Generation(v.get("generation").and_then(Value::as_i64).unwrap_or(-1))),
            (422, _) => {
                let first = v.get("detail").and_then(|d| d.get(0));
                Err(Stop::Malformed(first.map_or_else(|| "HTTP 422".into(), |d| format!("{} {}", d["loc"], d["msg"]))))
            }
            (200..=299, "ACCESS_DENIED" | "QUARANTINED") => Err(Stop::Refused(match word("reason") {
                r if r.is_empty() => status.clone(),
                r => r,
            })),
            (300..=399, _) => Err(Stop::Refused(say("that URL redirects to another; enter the final one (https?)").into())),
            (404 | 405 | 410 | 501, _) | (200..=299, _) => Err(Stop::Refused(say("that URL is not a CMSync server").into())),
            _ => Err(Stop::Unreachable(format!("HTTP {code}"))),
        }
    }

    fn identity(&self) -> Value {
        let me = &self.job.me;
        json!({"protocolVersion": PROTOCOL, "playerUuid": me.uuid, "playerName": me.name, "serverId": me.server_id,
            "serverName": me.server_id, "mcVersion": me.mc, "modVersion": concat!("sunset-", env!("CARGO_PKG_VERSION"))})
    }

    /// Pushes a batch; one refused as malformed is cut in two until the bad record is alone.
    fn push(&self, generation: i64, changes: &[Change], done: &mut Done) -> Result<(), Stop> {
        let mut body = self.identity();
        body["generation"] = json!(generation);
        body["baseHash"] = Value::Null;
        body["fullHash"] = json!("");
        body["changes"] = changes.iter().map(|c| c.2.clone()).collect();
        match self.call("/api/push", Some(&body)) {
            Ok(_) => done.sent.extend(changes.iter().map(|c| (c.0.clone(), c.1.clone()))),
            Err(Stop::Malformed(_)) if changes.len() > 1 => {
                let (a, b) = changes.split_at(changes.len() / 2);
                self.push(generation, a, done)?;
                self.push(generation, b, done)?;
            }
            Err(Stop::Malformed(why)) => {
                // Alone and still refused: a clock that runs ahead would refuse them all.
                if why.contains("future") {
                    return Err(Stop::Refused(say("your computer's clock is ahead").into()));
                }
                done.refused += 1;
                done.sent.extend(changes.iter().map(|c| (c.0.clone(), c.1.clone())));
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }

    fn round(&self) -> Result<Done, Stop> {
        let job = self.job;
        let mut generation = job.generation;
        if job.handshake || generation.is_none() {
            let v = self.call("/api/handshake", Some(&self.identity()))?;
            let now = v.get("generation").and_then(Value::as_i64).unwrap_or(0);
            if generation.is_some_and(|g| g != now) {
                return Err(Stop::Generation(now));
            }
            generation = Some(now);
        }
        let generation = generation.unwrap_or(0);
        let mut done = Done { generation, ..Done::default() };
        for batch in batches(&job.changes) {
            self.push(generation, batch, &mut done)?;
        }
        let me = &job.me;
        let mut path = format!("/api/pull?serverId={}&playerUuid={}", encode(&me.server_id), encode(&me.uuid));
        if job.revision > 0 {
            path += &format!("&since={}", job.revision);
        }
        path += &format!("&px={}&py={}&pz={}&dim={}", job.at[0], job.at[1], job.at[2], encode(&job.dim));
        let v = self.call(&path, None)?;
        let now = v.get("generation").and_then(Value::as_i64).unwrap_or(generation);
        if now != generation {
            return Err(Stop::Generation(now));
        }
        let list = |k: &str| v.get(k).and_then(Value::as_array).cloned().unwrap_or_default();
        done.revision = v.get("revision").and_then(Value::as_i64).unwrap_or(0);
        done.containers = v.get("containers").and_then(Value::as_i64).unwrap_or(0);
        done.records = list("changes").iter().filter_map(record).collect();
        done.gone = list("tombstones")
            .iter()
            .filter_map(|t| {
                let at = crate::time::canonical(t.get("deleted_at")?.as_str()?)?;
                Some((t.get("key")?.as_str()?.to_string(), parse_pos(t.get("pos")?.as_str()?)?, at))
            })
            .collect();
        for (k, n) in v.get("owners").and_then(Value::as_object).into_iter().flatten() {
            if let Some(n) = n.as_str() {
                done.owners.insert(k.clone(), n.to_string());
            }
        }
        Ok(done)
    }
}

/// The changes in pushes of a sensible size; a record that is huge on its own goes alone.
fn batches(changes: &[Change]) -> Vec<&[Change]> {
    let (mut out, mut from, mut text) = (Vec::new(), 0, 0);
    for (n, c) in changes.iter().enumerate() {
        let size = c.2.to_string().len();
        if n > from && (n - from == BATCH || text + size > BATCH_TEXT) {
            out.push(&changes[from..n]);
            (from, text) = (n, 0);
        }
        text += size;
    }
    if from < changes.len() {
        out.push(&changes[from..]);
    }
    out
}

pub fn run(job: &Job) -> Outcome {
    match (Client { job }).round() {
        Ok(done) => Outcome::Done(done),
        Err(Stop::Generation(g)) => Outcome::Generation(g),
        Err(Stop::Unreachable(e)) => Outcome::Unreachable(e),
        Err(Stop::Refused(e) | Stop::Malformed(e)) => Outcome::Refused(e),
    }
}

/// The thread that talks to the server, started with the first job.
#[derive(Default)]
pub struct Worker {
    ends: Option<(Sender<Job>, Receiver<Reply>)>,
    pub busy: bool,
}

impl Worker {
    pub fn send(&mut self, job: Job) {
        let (jobs, _) = self.ends.get_or_insert_with(|| {
            let (jobs, inbox) = channel::<Job>();
            let (out, replies) = channel();
            let _ = std::thread::Builder::new().name("chesttracker-sync".into()).spawn(move || {
                while let Ok(job) = inbox.recv() {
                    let outcome = run(&job);
                    if out.send(Reply { url: job.url, server_id: job.me.server_id, outcome }).is_err() {
                        break;
                    }
                }
            });
            (jobs, replies)
        });
        self.busy = jobs.send(job).is_ok();
        if !self.busy {
            self.ends = None;
        }
    }

    pub fn poll(&mut self) -> Option<Reply> {
        match self.ends.as_ref()?.1.try_recv() {
            Ok(reply) => {
                self.busy = false;
                Some(reply)
            }
            Err(TryRecvError::Empty) => None,
            Err(TryRecvError::Disconnected) => {
                // The thread died: the next job starts another.
                self.ends = None;
                self.busy = false;
                None
            }
        }
    }
}

/// The id the Java mod gives a multiplayer server: its address made safe for a file name.
pub fn server_id(address: &str) -> String {
    let address = address.trim().strip_suffix(":25565").unwrap_or(address.trim());
    let safe: String = address
        .to_lowercase()
        .chars()
        .map(|c| if "/\n\r\t\0\u{c}`?*\\<>|\":.".contains(c) { '_' } else { c })
        .collect();
    format!("multiplayer/{safe}")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_the_java_mods() {
        assert_eq!(server_id("MC.Hypixel.net"), "multiplayer/mc_hypixel_net");
        assert_eq!(server_id("fabriccraft.net:25565"), "multiplayer/fabriccraft_net");
        assert_eq!(server_id("play.x.org:25570"), "multiplayer/play_x_org_25570");
    }

    #[test]
    fn urls() {
        assert_eq!(base_url(" sync.example.org:8080/ ").unwrap(), "http://sync.example.org:8080");
        assert_eq!(base_url("https://a.b/c/").unwrap(), "https://a.b/c");
        assert!(base_url("localhost:8000").is_some());
        for bad in ["", "http", "ftp://a.b", "http://user@a.b"] {
            assert!(base_url(bad).is_none(), "{bad}");
        }
    }

    #[test]
    fn a_change_reads_back_as_the_record() {
        let mut bank = Bank::default();
        let rec = Record {
            items: vec![json!({"slot": 3, "id": "minecraft:dirt", "count": 2, "components": {"other:thing": {"op": "set", "value": {"a": [1, 2]}}}})],
            by: "u".into(),
            block: Some("minecraft:chest".into()),
            others: vec![[1, 2, 4]],
            name: Some(json!({"text": "Base"})),
            ..Record::default()
        };
        bank.observe("minecraft:the_end", [1, 2, 3], rec, "2026-01-01T00:00:00.000000000Z");
        let me = Identity { uuid: "u".into(), mc: "26.3".into(), ..Identity::default() };
        let place = ("minecraft:the_end".to_string(), [1, 2, 3]);
        let (_, _, v) = change(&bank, &place, &Pending::Put, &me).unwrap();
        let (key, pos, back) = record(&v).unwrap();
        assert_eq!((key, pos), place);
        assert_eq!(Some(&back), bank.get("minecraft:the_end", [1, 2, 3]));
    }

    #[test]
    fn batches_hold_everything_once() {
        let c = |n: usize| (("k".to_string(), [0; 3]), String::new(), json!("x".repeat(n)));
        assert!(batches(&[]).is_empty());
        let many: Vec<_> = (0..250).map(|_| c(5)).collect();
        assert_eq!(batches(&many).iter().map(|b| b.len()).collect::<Vec<_>>(), [100, 100, 50]);
        let big = [c(5), c(BATCH_TEXT), c(5), c(5)];
        assert_eq!(batches(&big).iter().map(|b| b.len()).collect::<Vec<_>>(), [1, 1, 2]);
    }

    /// Against a real server: `CT_TEST_URL=http://127.0.0.1:8123 CT_TEST_TOKEN=..`.
    #[test]
    fn two_players_share_a_server() {
        let Ok(url) = std::env::var("CT_TEST_URL") else { return };
        let token = std::env::var("CT_TEST_TOKEN").unwrap_or_default();
        let k = "minecraft:overworld";
        let id = |n: u32| format!("00000000-0000-0000-0000-{n:012}");
        let sync = |bank: &mut Bank, n: u32, token: &str| {
            let me = Identity { uuid: id(n), name: format!("P{n}"), server_id: "multiplayer/test_net".into(), mc: "26.3".into() };
            let changes = bank.pending.iter().filter_map(|(p, w)| change(bank, p, w, &me)).collect();
            let job = Job { url: url.clone(), token: token.into(), me, generation: bank.generation, revision: bank.revision, handshake: false, changes, at: [0, 64, 0], dim: k.into() };
            match run(&job) {
                Outcome::Done(d) => {
                    assert_eq!(d.refused, 0);
                    bank.generation = Some(d.generation);
                    bank.revision = d.revision;
                    bank.sent(&d.sent);
                    for (k, p, r) in d.records {
                        bank.merge(&k, p, r);
                    }
                    for (k, p, at) in d.gone {
                        bank.merge_delete(&k, p, &at);
                    }
                    Ok(())
                }
                other => Err(other),
            }
        };
        let item = |id: &str, n: i64| json!({"slot": 0, "id": id, "count": n, "components": {"minecraft:custom_name": {"op": "set", "value": "x"}}});
        let rec = |i: Vec<Value>| Record { items: i, others: vec![[2, 64, 1]], block: Some("minecraft:chest".into()), ..Record::default() };
        let (mut a, mut b) = (Bank::default(), Bank::default());
        assert!(matches!(sync(&mut a, 1, "wrong"), Err(Outcome::Refused(_))));
        a.observe(k, [1, 64, 1], rec(vec![item("minecraft:dirt", 5), item("minecraft:stone", 1)]), &crate::time::now());
        a.observe(k, [9, 64, 9], rec(vec![item("minecraft:tnt", 5)]), &crate::time::now());
        sync(&mut a, 1, &token).unwrap();
        assert!(a.pending.is_empty());
        sync(&mut b, 2, &token).unwrap();
        assert_eq!(b.keys.get(k).unwrap().len(), 2);
        assert_eq!(b.get(k, [1, 64, 1]).unwrap().items, a.get(k, [1, 64, 1]).unwrap().items);
        assert_eq!(b.get(k, [1, 64, 1]).unwrap().others, vec![[2, 64, 1]]);
        // B takes the dirt out and breaks the other chest: A sees both.
        b.observe(k, [1, 64, 1], rec(vec![item("minecraft:stone", 1)]), &crate::time::now());
        b.remove(k, [9, 64, 9], &crate::time::now());
        sync(&mut b, 2, &token).unwrap();
        sync(&mut a, 1, &token).unwrap();
        assert_eq!(a.get(k, [1, 64, 1]).unwrap().items.len(), 1);
        assert!(a.get(k, [9, 64, 9]).is_none());
        // Nothing left to say, and nothing comes back.
        sync(&mut b, 2, &token).unwrap();
        assert_eq!((b.count(), b.pending.len()), (1, 0));
        // A server that was wiped since is noticed before anything is pushed.
        a.generation = Some(a.generation.unwrap() + 1);
        a.observe(k, [5, 5, 5], rec(vec![item("minecraft:dirt", 1)]), &crate::time::now());
        assert!(matches!(sync(&mut a, 1, &token), Err(Outcome::Generation(_))));
    }
}
