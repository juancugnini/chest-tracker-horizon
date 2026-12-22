// The mod's page in Options > Mods opened: with a world open, this mod's own screen takes its
// place (the plugin opens it on its next tick), so there is one menu and not two.
fn chesttracker_page(game: &mut Game<'_>, i: usize) {
    let ours = game.settings.mods.installed.get(i).is_some_and(|m| m.id == "chesttracker");
    if ours && game.title.is_none() && game.player.is_some() {
        ::mod_chesttracker::page_asked();
        game.set_screen(Screen::Playing);
    }
}
