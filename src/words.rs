//! The mod's own texts, in the game's language. The code has them in English; here is the Spanish.
//! The settings' names are in the lang files, where the game's own screens read them too.
use std::fmt::Display;

use mod_api::ClientHost;

use crate::ID;

#[rustfmt::skip]
const SPANISH: &[(&str, &str)] = &[
    // The menu.
    ("Search", "Buscar"),
    ("Containers", "Cofres"),
    ("Ender chests", "Ender chests"),
    ("Share", "Compartir"),
    ("Sync", "Sync"),
    ("Settings", "Ajustes"),
    ("Highlight", "Resaltado"),
    ("Path", "Caminito"),
    ("General", "General"),
    ("Name, enchantment, potion...", "Nombre, encantamiento, poción..."),
    ("Sync off", "Sync apagado"),
    ("Synced", "Sincronizado"),
    ("Not synced", "Sin sincronizar"),
    ("{} saved", "{} guardados"),
    ("Clear", "Quitar"),
    ("Mark", "Marcar"),
    ("Clear marks", "Quitar marcas"),
    ("Mark all", "Marcar todos"),
    ("Back", "Volver"),
    ("Everywhere", "Todo"),
    ("Up to {} m", "Hasta {} m"),
    ("No limit", "Sin límite"),
    ("Distance", "Distancia"),
    ("{} (you)", "{} (vos)"),
    ("player {}", "jugador {}"),
    ("ALL", "ALL"),
    ("All players", "Todos los jugadores"),
    ("Nothing saved yet: open a chest", "Todavía no hay nada guardado: abrí un cofre"),
    ("No match in the ender chests known", "Nada coincide en los ender chests conocidos"),
    ("No match within that distance", "Nada coincide a esa distancia"),
    ("No match", "Nada coincide"),
    ("{} in 1 container", "{} en 1 contenedor"),
    ("{} in {} containers", "{} en {} contenedores"),
    (", in a shulker box", ", en shulker"),
    ("{}'s ender chest", "ender chest de {}"),
    ("your ender chest", "tu ender chest"),
    ("and {} more", "y {} más"),
    ("Click: mark these containers", "Click: marcar estos cofres"),
    ("Status: {}", "Estado: {}"),
    ("Sync with other players", "Sincronizar con otros jugadores"),
    ("Server URL", "URL del servidor"),
    ("https://sync.example.com", "https://sync.ejemplo.com"),
    ("Key", "Clave"),
    ("the same for everyone", "igual para todos"),
    ("Id of this Minecraft server", "Id de este servidor de Minecraft"),
    ("Save", "Guardar"),
    ("Preview", "Vista previa"),
    ("Loose", "Suelto"),
    ("In a shulker box", "En un shulker"),
    // The state of the sync.
    ("only works on servers, not in singleplayer", "solo funciona en servidores, no en un jugador"),
    ("off", "apagado"),
    ("connecting...", "conectando..."),
    ("the URL is not valid (example: https://sync.example.com)", "la URL no es válida (ejemplo: https://sync.ejemplo.com)"),
    ("could not save the settings: {}", "no pude guardar la configuración: {}"),
    ("synced ({} containers on the server)", "sincronizado ({} contenedores en el servidor)"),
    ("; it refused {}", "; {} no los aceptó"),
    ("no connection: {}", "sin conexión: {}"),
    ("the server refused: {}", "el servidor lo rechazó: {}"),
    (" (this server is \"{}\"; change it on the menu's Sync page)", " (este servidor es \"{}\"; se cambia en la página Sync del menú)"),
    ("wrong key", "clave incorrecta"),
    ("that URL redirects to another; enter the final one (https?)", "esa URL redirige a otra; poné la definitiva (¿https?)"),
    ("that URL is not a CMSync server", "esa URL no es un servidor CMSync"),
    ("your computer's clock is ahead", "la hora de tu PC está adelantada"),
    ("could not run curl ({}); it has to be installed", "no pude ejecutar curl ({}); hay que tenerlo instalado"),
    ("curl failed", "curl falló"),
    ("an answer with no HTTP status", "respuesta sin estado HTTP"),
    // In the chat.
    ("Could not read what is saved for this server; nothing will be saved this session, not to overwrite it",
     "No pude leer lo guardado de este servidor; en esta sesión no voy a guardar para no pisarlo"),
    ("Could not save: {}", "No pude guardar: {}"),
    ("1 container marked, {} m away", "1 contenedor marcado, a {} m"),
    ("{} containers marked, the nearest {} m away", "{} contenedores marcados, el más cercano a {} m"),
    ("no container in this dimension", "ningún contenedor en esta dimensión"),
    ("; also in an ender chest", "; también en un ender chest"),
    ("the server was wiped, but a copy of what is yours could not be saved", "el servidor se vació, pero no pude guardar una copia de lo tuyo"),
    ("the URL is not valid", "la URL no es válida"),
    ("no container within {} m", "ningún contenedor a menos de {} m"),
    ("; {} beyond the {} m chosen", "; {} más allá de los {} m elegidos"),
    ("; {} in other dimensions", "; {} en otras dimensiones"),
    ("Sync connected: {} containers on the server", "Sync conectado: {} contenedores en el servidor"),
    ("The sync server was wiped: starting over (a copy is in bank-before-wipe.json)",
     "El servidor de sync se vació: empiezo de cero (dejé una copia en bank-before-wipe.json)"),
    ("{} containers saved, {} changes to send. Sync: {}", "{} contenedores guardados, {} cambios por enviar. Sync: {}"),
    ("/ct search <text> | clear | status | sync. The menu opens with K", "/ct buscar <texto> | limpiar | estado | sync. El menú se abre con K"),
];

#[cfg(not(test))]
mod chosen {
    use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
    static ON: AtomicBool = AtomicBool::new(false);
    pub fn get() -> bool {
        ON.load(Relaxed)
    }
    pub fn set(on: bool) {
        ON.store(on, Relaxed);
    }
}

/// Each test has its own.
#[cfg(test)]
mod chosen {
    use std::cell::Cell;
    thread_local!(static ON: Cell<bool> = const { Cell::new(false) });
    pub fn get() -> bool {
        ON.get()
    }
    pub fn set(on: bool) {
        ON.set(on);
    }
}

/// Speaks the language the game is in now. The lang files say which one theirs is.
pub fn follow(host: &dyn ClientHost) {
    chosen::set(host.translate(&format!("{ID}.language")).as_deref() == Some("es"));
}

pub fn say(english: &'static str) -> &'static str {
    if !chosen::get() {
        return english;
    }
    SPANISH.iter().find(|w| w.0 == english).map_or(english, |w| w.1)
}

/// The text with each `{}` filled in, in order.
pub fn with(english: &'static str, values: &[&dyn Display]) -> String {
    let mut parts = say(english).split("{}");
    let mut out = parts.next().unwrap_or("").to_string();
    for (n, part) in parts.enumerate() {
        if let Some(v) = values.get(n) {
            out += &v.to_string();
        }
        out += part;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_text_is_in_both_languages() {
        let sources = [include_str!("ui.rs"), include_str!("lib.rs"), include_str!("sync.rs"), include_str!("http.rs")].concat();
        for (n, (en, es)) in SPANISH.iter().enumerate() {
            assert_eq!(en.matches("{}").count(), es.matches("{}").count(), "{en}");
            assert!(SPANISH[..n].iter().all(|w| w.0 != *en), "twice: {en}");
            assert!(sources.contains(&format!("{en:?}")), "not used: {en}");
        }
        for call in ["say(\"", "with(\""] {
            for (at, _) in sources.match_indices(call) {
                // Not the end of another name, as `starts_with`.
                if sources[..at].ends_with(|c: char| c.is_alphanumeric() || c == '_') {
                    continue;
                }
                let rest = &sources[at + call.len() - 1..];
                let known = SPANISH.iter().any(|w| rest.starts_with(&format!("{:?}", w.0)));
                assert!(known, "no Spanish for: {}", rest.lines().next().unwrap());
            }
        }
    }

    #[test]
    fn values_go_in_their_place() {
        assert_eq!(with("{} in {} containers", &[&"1.2k", &3]), "1.2k in 3 containers");
        chosen::set(true);
        assert_eq!(with("{} in {} containers", &[&"1.2k", &3]), "1.2k en 3 contenedores");
        assert_eq!(say("Back"), "Volver");
    }

    #[test]
    fn the_lang_files_have_the_same_texts() {
        let read = |s: &str| serde_json::from_str::<std::collections::BTreeMap<String, String>>(s).unwrap();
        let en = read(include_str!("../assets/chesttracker/lang/en_us.json"));
        assert_eq!(en["chesttracker.language"], "en");
        for s in [include_str!("../assets/chesttracker/lang/es_ar.json"), include_str!("../assets/chesttracker/lang/es_es.json"), include_str!("../assets/chesttracker/lang/es_mx.json")] {
            let es = read(s);
            assert_eq!(es["chesttracker.language"], "es");
            assert!(es.keys().eq(en.keys()));
        }
    }
}
