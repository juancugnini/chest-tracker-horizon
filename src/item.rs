//! Items between the game's NBT and the sync protocol's JSON, and what can be searched in them.
use mod_api::{ClientHost, Compound, ItemStack, Tag};
use serde_json::{Map, Number, Value, json};

/// Components whose value is free NBT: a byte in them is a number. Everywhere else a component's
/// byte is a yes or no, which JSON (and so the Java mod) writes as `true` / `false`.
const FREE_NBT: [&str; 4] = ["custom_data", "entity_data", "block_entity_data", "bucket_entity_data"];

fn float(text: String) -> Value {
    text.parse::<f64>().ok().and_then(Number::from_f64).map_or(Value::Null, Value::Number)
}

fn to_json(tag: &Tag, free: bool) -> Value {
    match tag {
        Tag::End => Value::Null,
        Tag::Byte(b) if !free && (*b == 0 || *b == 1) => Value::Bool(*b == 1),
        Tag::Byte(b) => json!(b),
        Tag::Short(v) => json!(v),
        Tag::Int(v) => json!(v),
        Tag::Long(v) => json!(v),
        // Through its shortest text, so 0.3 stays 0.3.
        Tag::Float(bits) => float(f32::from_bits(*bits).to_string()),
        Tag::Double(bits) => float(f64::from_bits(*bits).to_string()),
        Tag::ByteArray(v) => v.iter().map(|b| json!(*b as i8)).collect(),
        Tag::IntArray(v) => v.iter().map(|b| json!(b)).collect(),
        Tag::LongArray(v) => v.iter().map(|b| json!(b)).collect(),
        Tag::String(s) => Value::String(s.to_string_lossy().to_string()),
        Tag::List(v) => v
            .iter()
            .map(|t| match t {
                // A list of mixed kinds is stored with its odd ones wrapped as {"": value}.
                Tag::Compound(c) if c.len() == 1 && c.keys().next().is_some_and(|k| k.to_string_lossy().is_empty()) => {
                    c.values().next().map_or(Value::Null, |t| to_json(t, free))
                }
                t => to_json(t, free),
            })
            .collect(),
        Tag::Compound(c) => Value::Object(object(c, free)),
    }
}

fn object(c: &Compound, free: bool) -> Map<String, Value> {
    c.iter()
        .map(|(k, v)| {
            let k = k.to_string_lossy().to_string();
            let name = k.rsplit(':').next().unwrap_or(&k);
            let value = to_json(v, free || FREE_NBT.contains(&name) || name == "flight_duration");
            (k, value)
        })
        .collect()
}

fn from_json(v: &Value) -> Option<Tag> {
    Some(match v {
        Value::Null => return None,
        Value::Bool(b) => Tag::Byte(i8::from(*b)),
        Value::Number(n) => match n.as_i64() {
            Some(i) => i32::try_from(i).map_or(Tag::Long(i), Tag::Int),
            None => Tag::Double(n.as_f64()?.to_bits()),
        },
        Value::String(s) => Tag::String(s.as_str().into()),
        Value::Array(a) => Tag::List(a.iter().filter_map(from_json).collect()),
        Value::Object(o) => Tag::Compound(o.iter().filter_map(|(k, v)| Some((k.as_str().into(), from_json(v)?))).collect()),
    })
}

/// `{id, count, components}` as the game writes it, to the portable form.
pub fn portable(slot: usize, nbt: &Compound) -> Option<Value> {
    let o = object(nbt, false);
    let id = o.get("id")?.as_str()?.to_string();
    let count = o.get("count").and_then(Value::as_i64).unwrap_or(1);
    let mut components = Map::new();
    if let Some(Value::Object(patch)) = o.get("components") {
        for (k, v) in patch {
            match k.strip_prefix('!') {
                Some(k) => components.insert(k.to_string(), json!({"op": "remove"})),
                None => components.insert(k.clone(), json!({"op": "set", "value": v})),
            };
        }
    }
    Some(json!({"slot": slot, "id": id, "count": count, "components": components}))
}

/// The portable form back to what `ItemStack::from_nbt` reads, components only when asked.
fn game_nbt(item: &Value, components: bool) -> Option<Compound> {
    let mut patch = Map::new();
    for (k, v) in item.get("components").and_then(Value::as_object).into_iter().flatten().filter(|_| components) {
        match v.get("op").and_then(Value::as_str) {
            Some("set") => patch.insert(k.clone(), v.get("value")?.clone()),
            Some("remove") => patch.insert(format!("!{k}"), json!({})),
            _ => None,
        };
    }
    let mut out = json!({"id": item.get("id")?, "count": item.get("count").and_then(Value::as_i64).unwrap_or(1).max(1)});
    if !patch.is_empty() {
        out["components"] = Value::Object(patch);
    }
    match from_json(&out)? {
        Tag::Compound(c) => Some(c),
        _ => None,
    }
}

/// The game's stack, plain when this game can't read its components.
pub fn stack(host: &dyn ClientHost, item: &Value) -> Option<ItemStack> {
    // There is no item registry without the game.
    if cfg!(test) {
        return None;
    }
    [true, false].into_iter().find_map(|all| ItemStack::from_nbt(host, &game_nbt(item, all)?))
}

fn component<'a>(item: &'a Value, name: &str) -> Option<&'a Value> {
    item.get("components")?.get(format!("minecraft:{name}"))?.get("value")
}

/// An item with its contents: what a shulker box or bundle holds, in portable form.
fn inside(item: &Value) -> Vec<Value> {
    let mut out = Vec::new();
    let mut take = |slot: usize, v: &Value| {
        // Inside a component the stack is in the game's own form.
        let Some(id) = v.get("id") else { return };
        let mut components = Map::new();
        for (k, v) in v.get("components").and_then(Value::as_object).into_iter().flatten() {
            match k.strip_prefix('!') {
                Some(k) => components.insert(k.to_string(), json!({"op": "remove"})),
                None => components.insert(k.clone(), json!({"op": "set", "value": v})),
            };
        }
        let count = v.get("count").and_then(Value::as_i64).unwrap_or(1);
        out.push(json!({"slot": slot, "id": id, "count": count, "components": components}));
    };
    for (n, e) in component(item, "container").and_then(Value::as_array).into_iter().flatten().enumerate() {
        if let Some(i) = e.get("item") {
            take(e.get("slot").and_then(Value::as_u64).map_or(n, |s| s as usize), i);
        }
    }
    for (n, e) in component(item, "bundle_contents").and_then(Value::as_array).into_iter().flatten().enumerate() {
        take(n, e);
    }
    out
}

/// What a shulker box item puts in the world when placed.
pub fn placed_contents(item: &Value) -> Vec<Value> {
    if component(item, "container").is_some() { inside(item) } else { Vec::new() }
}

/// The item and everything inside it, at any depth: the item, how many, and whether it was inside
/// another one.
pub fn flatten(item: &Value, times: i64, nested: bool, out: &mut Vec<(Value, i64, bool)>) {
    if out.len() > 4096 {
        return;
    }
    let count = item.get("count").and_then(Value::as_i64).unwrap_or(1).max(1).saturating_mul(times);
    for i in inside(item) {
        flatten(&i, count, true, out);
    }
    out.push((item.clone(), count, nested));
}

/// What tells one kind of item from another: its id and components.
pub fn kind(item: &Value) -> String {
    let components = item.get("components").filter(|c| c.as_object().is_some_and(|c| !c.is_empty()));
    format!("{}{}", item.get("id").and_then(Value::as_str).unwrap_or(""), components.map(Value::to_string).unwrap_or_default())
}

const ROMAN: [&str; 11] = ["", "i", "ii", "iii", "iv", "v", "vi", "vii", "viii", "ix", "x"];

fn strings(v: &Value, out: &mut Vec<String>) {
    match v {
        Value::String(s) => out.push(s.clone()),
        Value::Array(a) => a.iter().for_each(|v| strings(v, out)),
        Value::Object(o) => o.iter().for_each(|(k, v)| {
            // Not the contents: those are found on their own.
            if k != "minecraft:container" && k != "minecraft:bundle_contents" && k != "minecraft:profile" {
                strings(v, out);
            }
        }),
        _ => {}
    }
}

/// Lowercase, without accents, `_` and `:` as spaces: what typed words are looked for in.
pub fn plain(s: &str) -> String {
    s.chars()
        .flat_map(char::to_lowercase)
        .map(|c| match c {
            'á' | 'à' | 'ä' | 'â' | 'ã' => 'a',
            'é' | 'è' | 'ë' | 'ê' => 'e',
            'í' | 'ì' | 'ï' | 'î' => 'i',
            'ó' | 'ò' | 'ö' | 'ô' | 'õ' => 'o',
            'ú' | 'ù' | 'ü' | 'û' => 'u',
            'ñ' => 'n',
            '_' | ':' | '/' | '.' => ' ',
            c => c,
        })
        .collect()
}

/// Everything an item can be found by: id, name, enchantments with their level, potion, lore,
/// custom data... `translate` gives a language key's words.
pub fn words(item: &Value, name: &str, translate: &dyn Fn(&str) -> Option<String>) -> String {
    let id = item.get("id").and_then(Value::as_str).unwrap_or("");
    let mut out = vec![name.to_string(), id.to_string()];
    let components = item.get("components").and_then(Value::as_object);
    for (k, v) in components.into_iter().flatten() {
        let Some(value) = v.get("value") else { continue };
        let short = k.strip_prefix("minecraft:").unwrap_or(k);
        match short {
            "container" | "bundle_contents" | "profile" => {}
            "enchantments" | "stored_enchantments" => {
                let levels = value.get("levels").unwrap_or(value);
                for (id, level) in levels.as_object().into_iter().flatten() {
                    let level = level.as_u64().unwrap_or(1) as usize;
                    let roman = ROMAN.get(level).copied().unwrap_or("");
                    out.push(format!("{id} {level} {roman}"));
                    if let Some(t) = translate(&format!("enchantment.{}", id.replacen(':', ".", 1))) {
                        out.push(format!("{t} {level} {roman}"));
                    }
                }
            }
            _ => {
                if short == "potion_contents"
                    && let Some(p) = value.get("potion").or(Some(value)).and_then(Value::as_str)
                {
                    out.push(p.to_string());
                }
                strings(value, &mut out);
                if short == "custom_data" {
                    out.push(value.to_string());
                }
            }
        }
    }
    plain(&out.join(" \n "))
}

/// Every word typed is in the text; one of up to two letters or a number only as a whole word,
/// so "sharpness 1" doesn't match level 10, nor "v" every item with a v.
pub fn matches(text: &str, query: &[String]) -> bool {
    query.iter().all(|w| {
        if w.len() <= 2 || w.bytes().all(|b| b.is_ascii_digit()) {
            text.split(|c: char| !c.is_alphanumeric()).any(|t| t == w)
        } else {
            text.contains(w.as_str())
        }
    })
}

pub fn query(text: &str) -> Vec<String> {
    plain(text).split_whitespace().map(str::to_string).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nbt(v: Value) -> Compound {
        match from_json(&v) {
            Some(Tag::Compound(c)) => c,
            _ => panic!(),
        }
    }

    fn shulker() -> Value {
        portable(
            4,
            &nbt(json!({"id": "minecraft:shulker_box", "count": 1, "components": {
                "minecraft:custom_name": "Herramientas",
                "!minecraft:lore": {},
                "minecraft:container": [
                    {"slot": 2, "item": {"id": "minecraft:diamond_pickaxe", "count": 1, "components": {"minecraft:enchantments": {"minecraft:efficiency": 5}}}},
                    {"slot": 9, "item": {"id": "minecraft:cobblestone", "count": 64}}
                ]}})),
        )
        .unwrap()
    }

    #[test]
    fn portable_form_is_the_protocols() {
        let s = shulker();
        assert_eq!(s["slot"], 4);
        assert_eq!(s["components"]["minecraft:lore"], json!({"op": "remove"}));
        assert_eq!(s["components"]["minecraft:custom_name"], json!({"op": "set", "value": "Herramientas"}));
        // And back, nothing lost.
        assert_eq!(portable(4, &game_nbt(&s, true).unwrap()).unwrap(), s);
        assert!(game_nbt(&s, false).unwrap().len() == 2);
    }

    #[test]
    fn bytes_are_yes_or_no_except_in_free_nbt() {
        let mut c = Compound::new();
        c.insert("minecraft:unbreakable_like".into(), Tag::Byte(1));
        let mut free = Compound::new();
        free.insert("flag".into(), Tag::Byte(1));
        free.insert("f".into(), Tag::Float(0.3f32.to_bits()));
        c.insert("minecraft:custom_data".into(), Tag::Compound(free));
        let o = object(&c, false);
        assert_eq!(o["minecraft:unbreakable_like"], json!(true));
        assert_eq!(o["minecraft:custom_data"], json!({"flag": 1, "f": 0.3}));
    }

    #[test]
    fn finds_what_is_inside_shulkers() {
        let mut out = Vec::new();
        flatten(&shulker(), 1, false, &mut out);
        assert_eq!(out.len(), 3);
        let pick = &out[0];
        assert!(pick.2);
        let none = |_: &str| None;
        let text = words(&pick.0, "Diamond Pickaxe", &none);
        assert!(matches(&text, &query("diamond efficiency 5")));
        assert!(matches(&text, &query("Efficiency V")));
        assert!(!matches(&text, &query("efficiency 4")));
        assert_eq!(out[1].1, 64);
        // The box itself is found by its name, not by what it holds.
        let text = words(&out[2].0, "Herramientas", &none);
        assert!(matches(&text, &query("herramientas")) && !matches(&text, &query("cobblestone")));
        assert_eq!(placed_contents(&shulker()).len(), 2);
    }

    #[test]
    fn accents_and_translations() {
        let item = json!({"id": "minecraft:enchanted_book", "count": 1, "components": {"minecraft:stored_enchantments": {"op": "set", "value": {"minecraft:mending": 1}}}});
        let es = |k: &str| (k == "enchantment.minecraft.mending").then(|| "Reparación".to_string());
        assert!(matches(&words(&item, "Libro encantado", &es), &query("reparacion libro")));
    }
}
