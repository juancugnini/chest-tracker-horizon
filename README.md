# Chest Tracker for Horizon and Sunset

A client-side native mod for [Horizon](https://playhorizon.dev), the Minecraft: Java Edition client
rewritten in Rust, and for its fork Sunset. It remembers what is inside every container you open,
lets you search all of it, and shows you where it is: highlighted in the world, with an optional
trail that walks you there.

It works fully offline. If you want, it can also share containers with your friends through a
CMSync v2 server.

![Highlight settings](docs/highlight.png)

## Features

- **Remembers containers.** Chests (single, double, trapped, copper), barrels, shulker boxes, hoppers,
  dispensers, droppers, crafters, furnaces, brewing stands and ender chests.
- **No ghost items.** Contents are read again on every change while a container is open, so what you
  take out is forgotten at once. A container that is broken is removed from the list.
- **Deep search.** By name, enchantment, potion or any other item component, also inside shulker boxes
  and bundles.
- **Shulker box preview.** Hover a shulker box in the menu to see what it holds, slot by slot.
- **Highlights in the world**, in eight styles (box and fill, outline, fill, corners, light beam, glow,
  scanner, running lights) and six palettes (plain, rainbow, galaxy, fire, ocean, neon), through walls
  or only in plain sight. They clear themselves after a time you choose.
- **Highlights inside containers.** Open a marked chest and the matching slots carry the same effect
  (all but the beam). A shulker box holding what you want is marked in its own colour.
- **Path to the container.** A trail of ants, or dashes, along a way that can be walked: around walls,
  up steps, through doors, water, ladders and holes.
- **Ender chests per player.** Pick ALL or a player's head; hover it to see the name.
- **Distance limit**, to show only what is within a radius.
- **Optional sync** with other players.

![Path settings](docs/path.png)

## Requirements

A native mod is compiled for one exact build of the client, so the package has to match yours:

| Client | Build | Status |
| --- | --- | --- |
| Sunset (Minecraft 26.3) | `9defaa0` | Installed and in use |
| Horizon Nightly 2026-12-20 (Minecraft 26.3) | `c666da0` | Earlier versions compile and pass the tests; 0.8.0 **not yet compiled there, nor tried in game** |

Sync also needs the `curl` program, which most systems already have. Only Linux has been tried.

## Installation

Download the `.hmod` for your client from the
[latest release](https://github.com/juancugnini/chest-tracker-horizon/releases/latest).

The file holds the source code, and the launcher compiles it on your computer. That takes a few
minutes. Native mods run **outside any sandbox**, with your user's rights: install only those you trust.

### Sunset

```sh
sunset-launcher plugins add chesttracker-0.8.0-sunset-9defaa0.hmod
```

Restart the game when it finishes.

### Horizon (experimental)

1. Copy the Horizon `.hmod` to `horizon-mods/chesttracker.hmod` in your instance's folder.
2. Add the line `mod.chesttracker:true` to `horizon-mods.txt` in that same folder.
3. Build it. The flag allows native code on that install, and the launcher remembers it:

```sh
horizon-launcher native-build --trust-native-code
```

## Usage

Open containers as you normally do: each one is saved as you see it. Then press **K**, or open the
mod's page in the game's options while in a world. Both show the same menu.

- **Click an item** to highlight every container that has it.
- **Type and press Enter** to highlight everything that matches.
- Green means the item is loose in the container; violet, that it is only inside a shulker box or
  bundle. With an animated palette both flow through its colours.

The menu key can be changed in the controls. There is also a key to clear the highlight, with no
default.

### Commands

| Command | What it does |
| --- | --- |
| `/ct search <text>` | Searches and highlights |
| `/ct clear` | Clears the highlight |
| `/ct status` | Shows how much is saved and the state of the sync |
| `/ct sync` | Syncs now |

They also have Spanish names: `buscar`, `limpiar` and `estado`.

### Language

The menu, messages and settings follow the game's language: Spanish when the game is in Spanish
(Argentina, Spain or Mexico), and English in any other.

## Settings

| Page | Setting | Default |
| --- | --- | --- |
| Highlight | Style and palette | Glow, rainbow |
| | Effect speed, line width, fill opacity, pulse | 1, 2.5, 25 %, on |
| | Time highlighted, 5 to 600 seconds | 60 |
| | Colours for loose and nested items (plain palette) | Green, violet |
| | See through walls | On |
| Path | Show the path | Off |
| | How many containers it leads to, 1 to 5 | 1 |
| | Ants or dashes | Ants |
| General | Distance in blocks (0 is no limit) | 0 |
| | Remember containers | On |
| | Show coordinates | Off |
| | Mark the slots inside containers | On |
| Sync | Seconds between syncs, 2 to 120 | 5 |
| | Share your ender chest | On |

Each style as it looks on a slot, over time:

![Slot effects](docs/slots.png)

## Sync

Sync is off until you set it up. On the **Sync** page enter the server's URL and key, and turn it on.
Everyone with the same URL and key shares their containers.

It speaks CMSync v2, the protocol of the Java mod
[chesttrackermultiplayersync](https://github.com/usernamelocker/chesttrackermultiplayersync), and was
written from the protocol, with none of that mod's code. It has been tested against that project's
server run locally, not yet alongside the Java mod or over HTTPS.

Use an `https://` address when you can: over plain `http://` the key and contents travel unencrypted.

## Your data

Everything is kept on your computer, in the instance's `horizon-mod-data/chesttracker/` folder:

- `mp/<server>/bank.json` and `sp/<world>/bank.json`: the containers of each server or world. Copy it
  with the game closed to back it up.
- `sync.json`: the sync address and **your key, in plain text. Never share this file.**

Nothing leaves your computer unless you turn sync on.

## Known limits

- The path only knows the chunks that are loaded. When it finds no way, it goes as near as it can and
  then straight on.
- The path may take long falls when there is no gentler way down. **Look before you jump.**
- A container someone else changes is updated when you open it again, or through sync.
- With no world open, the mod's page in the options shows the client's own settings list instead of the menu.

## Development

| File | What is in it |
| --- | --- |
| `src/lib.rs` | The mod itself: events, settings, commands |
| `src/bank.rs` | Saved containers and pending changes |
| `src/index.rs`, `src/item.rs` | Search, and items to and from JSON |
| `src/world.rs` | Which blocks are containers; reading open menus |
| `src/style.rs`, `src/path.rs` | Highlights and the path |
| `src/ui.rs`, `src/look.rs` | The menu |
| `src/sync.rs`, `src/http.rs` | The CMSync v2 client |
| `src/words.rs` | The texts in Spanish; the code has them in English |
| `src/mixins/page_hook.rs` | Opens the menu from the options page |
| `src/shots.rs` | Tests that draw every page and press its buttons |

The scripts are written for the author's Linux setup; their paths can be changed with the variables
named in each one.

- `./check.sh` compiles and runs the tests. It needs the client's source at `.horizon/fork-sdk/source`,
  which is not included here. Set `CT_TEST_URL` and `CT_TEST_TOKEN` to also test against a CMSync server.
- `./package.sh` packs the mod for Sunset and installs it. `NO_INSTALL=1` only packs it.
- `./package-horizon.sh` packs it for the Horizon build your launcher has selected. `INSTALL=1` also
  installs it.

To support another client build, change the pins under `[native]` in `horizon-mod.toml`.

The images above are drawn by the tests, not captured in game.

## Credits

- Inspired by Chest Tracker and
  [chesttrackermultiplayersync](https://github.com/usernamelocker/chesttrackermultiplayersync).
- [Sora](https://github.com/sora-xor/sora-font) typeface, SIL Open Font License 1.1.
- [Lucide](https://lucide.dev) icons, ISC License.

## License

[MIT](LICENSE). The font and icons keep their own licences, in `assets/chesttracker/licenses/`.

Not affiliated with Mojang, Microsoft, Horizon or Sunset.
