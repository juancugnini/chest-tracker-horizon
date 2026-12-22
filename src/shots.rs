//! Draws the menu without the game and presses what it shows. With CT_SHOTS set to a folder it
//! leaves what was drawn there, to be turned into pictures.
use std::cell::RefCell;
use std::collections::BTreeMap;

use mod_api::client::hud_layout::PoseOp;
use mod_api::prelude::*;
use mod_api::text::{TextContent, TextFormError, TextObject};
use mod_api::{ClientHost, DrawContext, GuiClipRefusal, GuiDraw, Host, ItemStack, SettingValue, Text};
use serde_json::{Value, json};

use crate::bank::Record;
use crate::{ID, State, settings};

pub struct Fake {
    settings: RefCell<BTreeMap<String, String>>,
    lang: Value,
    widths: Value,
}

impl Fake {
    pub fn new() -> Self {
        Self::speaking(include_str!("../assets/chesttracker/lang/es_ar.json"))
    }

    fn speaking(lang: &str) -> Self {
        let widths = std::env::var("CT_WIDTHS").ok().and_then(|p| std::fs::read(p).ok()).and_then(|b| serde_json::from_slice(&b).ok());
        Self {
            settings: RefCell::default(),
            lang: serde_json::from_str(lang).unwrap(),
            widths: widths.unwrap_or(Value::Null),
        }
    }

    fn read(&self, key: &str) -> Option<SettingValue> {
        let spec = settings().into_iter().find(|s| s.key == key)?;
        Some(spec.read(self.settings.borrow().get(key).map(String::as_str)))
    }
}

fn plain(t: &Text) -> (&str, &str) {
    let TextContent::Literal(s) = &t.content else { panic!("only literals are drawn") };
    (s, t.style.font.as_deref().unwrap_or(""))
}

impl Host for Fake {}
mod_api::impl_host_areas!(Fake, except(config));
impl ConfigHost for Fake {
    fn set_setting(&self, mod_id: &str, key: &str, value: &str) {
        assert_eq!(mod_id, ID);
        self.settings.borrow_mut().insert(key.into(), value.into());
    }
}
impl ClientHost for Fake {}
mod_api::impl_client_host_areas!(Fake, except(client_input, client_options, client_text, config));
impl ClientInputClientHost for Fake {
    fn millis(&self) -> u64 {
        1_300
    }
}
impl ClientOptionsClientHost for Fake {
    fn gui_scale(&self) -> Option<u32> {
        Some(3)
    }
}
impl ClientTextClientHost for Fake {
    fn text_width(&self, text: &Text) -> Result<i32, TextFormError> {
        let (s, font) = plain(text);
        let table = &self.widths[font.trim_start_matches("chesttracker:")];
        Ok(s.chars().map(|c| table[c.to_string()].as_f64().unwrap_or(4.3)).sum::<f64>().ceil() as i32)
    }
}
impl ConfigClientHost for Fake {
    fn translate(&self, key: &str) -> Option<String> {
        self.lang[key].as_str().map(String::from)
    }
    fn setting_bool(&self, key: &str) -> Option<bool> {
        if let Some(SettingValue::Toggle(v)) = self.read(key) { Some(v) } else { None }
    }
    fn setting_choice(&self, key: &str) -> Option<u32> {
        if let Some(SettingValue::Choice(v)) = self.read(key) { Some(v as u32) } else { None }
    }
    fn setting_f64(&self, key: &str) -> Option<f64> {
        if let Some(SettingValue::Range(v)) = self.read(key) { Some(v) } else { None }
    }
    fn setting_color(&self, key: &str) -> Option<u32> {
        if let Some(SettingValue::Color(v)) = self.read(key) { Some(v) } else { None }
    }
}

struct Paper {
    size: [f32; 2],
    ops: Vec<Value>,
    clips: usize,
}

impl DrawContext for Paper {
    fn size(&self) -> [f32; 2] {
        self.size
    }
    fn fill(&mut self, r: [f32; 4], c: u32) {
        assert!(r.iter().all(|v| v.is_finite()) && r[2] >= 0.0 && r[3] >= 0.0, "{r:?}");
        self.ops.push(json!({"fill": r, "c": c}));
    }
    fn quad(&mut self, p: [[f32; 2]; 4], c: u32) {
        self.ops.push(json!({"quad": p, "c": c}));
    }
    fn push_clip(&mut self, r: [f32; 4]) -> Result<(), GuiClipRefusal> {
        self.clips += 1;
        self.ops.push(json!({"clip": r}));
        Ok(())
    }
    fn pop_clip(&mut self) -> Result<(), GuiClipRefusal> {
        self.clips -= 1;
        self.ops.push(json!({"clip": null}));
        Ok(())
    }
    fn gui_paint(&mut self, draws: &[GuiDraw]) -> Result<(), TextFormError> {
        for d in draws {
            let GuiDraw::Text { text, x, y, color, .. } = d else { continue };
            if let TextContent::Object(TextObject::Player { profile, .. }) = &text.content {
                let GuiDraw::Push(pose) = &draws[0] else { panic!() };
                let [PoseOp::Translate(x, y), PoseOp::Scale(s, _)] = pose[..] else { panic!() };
                self.ops.push(json!({"text": profile.name, "head": [x, y, 8.0 * s], "at": [x, y]}));
                continue;
            }
            let (s, font) = plain(text);
            self.ops.push(json!({"text": s, "font": font, "at": [x, y], "c": color}));
        }
        Ok(())
    }
    fn gui_tooltip(&mut self, lines: &[Text], at: [f32; 2]) -> Result<(), TextFormError> {
        self.ops.push(json!({"tip": lines.iter().map(|l| plain(l).0).collect::<Vec<_>>(), "at": at}));
        Ok(())
    }
    fn gui_draw_item_with(&mut self, _: &ItemStack, _: [f32; 2], _: Option<&str>) {}
}

const SIZE: [f32; 2] = [609.0, 397.0];

fn paint(st: &mut State, host: &Fake, size: [f32; 2], mouse: [f32; 2], name: &str) -> Vec<Value> {
    let mut paper = Paper { size, ops: vec![], clips: 0 };
    st.draw_screen(host, &mut paper, mouse);
    assert_eq!(paper.clips, 0);
    if let Ok(dir) = std::env::var("CT_SHOTS") {
        std::fs::write(format!("{dir}/{name}.json"), json!({"size": size, "ops": paper.ops}).to_string()).unwrap();
    }
    paper.ops
}

/// Where a text was drawn, a little inside it.
fn find(ops: &[Value], text: &str) -> [f32; 2] {
    let at = &ops.iter().rev().find(|o| o["text"] == text).unwrap_or_else(|| panic!("{text} is not drawn"))["at"];
    [at[0].as_f64().unwrap() as f32 + 2.0, at[1].as_f64().unwrap() as f32 + 4.0]
}

/// How many items the grid has.
fn items(ops: &[Value]) -> usize {
    ops.iter().filter(|o| o["text"] == "?").count()
}

fn state(host: &Fake) -> State {
    let mut st = State { world: Some("w".into()), server_id: Some("multiplayer/x".into()), dim: "minecraft:overworld".into(), ..State::default() };
    st.me.uuid = "me".into();
    st.me.name = "Aioros".into();
    st.bank.owners.insert("other".into(), "Pepe".into());
    let items = |n: usize| (0..n).map(|i| json!({"id": format!("minecraft:thing_{i}"), "count": 1 + i * 37, "slot": i, "components": {}})).collect::<Vec<_>>();
    for (key, n) in [("minecraft:overworld", 90), ("chesttracker:ender_chest/me", 7), ("chesttracker:ender_chest/other", 12)] {
        let rec = Record { items: items(n), updated_at: "2026-01-01T00:00:00.000000000Z".into(), ..Record::default() };
        st.bank.observe(key, [0, 64, 0], rec, "2026-01-01T00:00:00.000000000Z");
    }
    st.index.step(host, &st.bank, u64::MAX);
    st.open_menu(host);
    st
}

#[test]
fn the_menu_shows_and_changes_everything() {
    let host = &Fake::new();
    let st = &mut state(host);
    let away = [0.0; 2];
    let ops = paint(st, host, SIZE, away, "cofres");
    let press = |st: &mut State, at| {
        st.press(host, at, 0, 0);
        st.release(0);
    };

    press(st, find(&ops, "Ender chests"));
    let ops = paint(st, host, SIZE, away, "ender");
    let pepe = find(&ops, "Pepe");
    let over_pepe = paint(st, host, SIZE, pepe, "ender-pepe");
    assert_eq!(over_pepe.last().unwrap()["tip"], json!(["Pepe"]));
    press(st, pepe);
    assert_eq!(items(&paint(st, host, SIZE, pepe, "ender-pepe")), 12);
    press(st, find(&ops, "Aioros"));
    assert_eq!(items(&paint(st, host, SIZE, away, "x")), 7);
    press(st, find(&ops, "ALL"));
    assert_eq!(items(&paint(st, host, SIZE, away, "x")), 12);

    press(st, find(&ops, "Sync"));
    let ops = paint(st, host, SIZE, away, "sync");
    press(st, find(&ops, "https://sync.ejemplo.com"));
    for c in "http://a.b".chars() {
        st.typed(host, c);
    }
    find(&paint(st, host, SIZE, away, "sync-escrito"), "http://a.b");

    press(st, find(&ops, "Resaltado"));
    let ops = paint(st, host, SIZE, away, "resaltado");
    press(st, find(&ops, "Escáner"));
    press(st, find(&ops, "Fuego"));
    assert_eq!((host.setting_choice("style"), host.setting_choice("colors")), (Some(6), Some(3)));
    paint(st, host, SIZE, find(&ops, "Colores"), "resaltado-cambiado");
    st.scroll(-100.0);
    paint(st, host, SIZE, away, "x");
    let ops = paint(st, host, SIZE, away, "resaltado-abajo");
    let [x, y] = find(&ops, "Color del resaltado");
    let before = host.setting_color("color_loose");
    press(st, [x + 60.0, y + 15.0]);
    assert_ne!(host.setting_color("color_loose"), before);

    press(st, find(&ops, "Caminito"));
    let ops = paint(st, host, SIZE, away, "caminito");
    press(st, find(&ops, "Mostrar el camino"));
    assert_eq!(host.setting_bool("path"), Some(true));

    press(st, find(&ops, "General"));
    let ops = paint(st, host, SIZE, away, "general");
    press(st, find(&ops, "Mostrar coordenadas"));
    assert_eq!(host.setting_bool("show_coords"), Some(true));
    let [x, y] = find(&ops, "Distancia (bloques, 0 = sin límite)");
    st.press(host, [x + 40.0, y + 15.0], 0, 0);
    st.drag(host, [x + 2000.0, y]);
    st.release(0);
    assert_eq!(host.setting_f64("distance"), Some(1000.0));
    paint(st, host, SIZE, away, "general-cambiado");
}

#[test]
fn every_page_fits_other_windows() {
    let host = &Fake::new();
    for size in [[320.0, 240.0], [427.0, 240.0], [1280.0, 720.0]] {
        let st = &mut state(host);
        for page in ["Cofres", "Ender chests", "Sync", "Resaltado", "Caminito", "General"] {
            let ops = paint(st, host, size, [0.0; 2], &format!("{}-{page}", size[0]));
            st.press(host, find(&ops, page), 0, 0);
            st.release(0);
            paint(st, host, size, [0.0; 2], &format!("{}-{page}", size[0]));
        }
    }
}

#[test]
fn many_players_still_fit() {
    let host = &Fake::new();
    let st = &mut state(host);
    for n in 0..150 {
        let rec = Record { items: vec![json!({"id": "minecraft:a", "count": 1, "slot": 0, "components": {}})], updated_at: "2026-01-01T00:00:00.000000000Z".into(), ..Record::default() };
        st.bank.owners.insert(format!("u{n}"), format!("Jugador{n:03}"));
        st.bank.observe(&format!("chesttracker:ender_chest/u{n}"), [0; 3], rec, "2026-01-01T00:00:00.000000000Z");
    }
    let ops = paint(st, host, SIZE, [0.0; 2], "x");
    st.press(host, find(&ops, "Ender chests"), 0, 0);
    let ops = paint(st, host, SIZE, [0.0; 2], "ender-muchos");
    let heads = ops.iter().filter(|o| o["head"].is_array()).count();
    st.press(host, find(&ops, &format!("+{}", 152 - heads)), 0, 0);
    find(&paint(st, host, SIZE, [0.0; 2], "jugadores"), "Todos los jugadores");
}

#[test]
fn marks_go_when_their_time_is_over() {
    let host = &Fake::new();
    let st = &mut state(host);
    st.start_search(host, crate::index::Search::Words(crate::item::query("a")), "a".into());
    let since = st.active.as_ref().unwrap().since;
    st.now = since + 59_000;
    st.expire(host);
    assert!(st.active.is_some());
    st.now = since + 60_000;
    st.expire(host);
    assert!(st.active.is_none());
}

#[test]
fn an_english_game_has_an_english_menu() {
    let host = &Fake::speaking(include_str!("../assets/chesttracker/lang/en_us.json"));
    for size in [[320.0, 240.0], SIZE] {
        let st = &mut state(host);
        for (page, text) in [
            ("Containers", "Everywhere"),
            ("Ender chests", "ALL"),
            ("Sync", "Sync with other players"),
            ("Highlight", "Preview"),
            ("Path", "Show the path"),
            ("General", "Show coordinates"),
        ] {
            let name = format!("en-{}-{page}", size[0]);
            let ops = paint(st, host, size, [0.0; 2], &name);
            st.press(host, find(&ops, page), 0, 0);
            st.release(0);
            let ops = paint(st, host, size, [0.0; 2], &name);
            find(&ops, text);
            for o in &ops {
                let s = o["text"].as_str().unwrap_or("");
                assert!(!s.contains(['á', 'é', 'í', 'ó', 'ú', 'ñ', '¿']), "{s}");
            }
        }
    }
}
