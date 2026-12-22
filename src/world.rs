//! What the world tells: which blocks are containers, which are one double chest, and the
//! containers' contents while their menu is open.
use mod_api::{ClientHost, ItemStack, LevelRef, MenuRef, MenuSlotKind};
use serde_json::Value;

use crate::bank::{Pos, as_long};
use crate::item;

/// How many slots the block's menu has before the player's own, or None for a block that keeps
/// nothing. `double` is for a double chest.
pub fn size_of(block: &str, double: bool) -> Option<usize> {
    let name = block.strip_prefix("minecraft:").unwrap_or(block);
    Some(match name {
        "ender_chest" => 27,
        "barrel" => 27,
        "hopper" => 5,
        "dispenser" | "dropper" | "crafter" => 9,
        "furnace" | "blast_furnace" | "smoker" => 3,
        "brewing_stand" => 5,
        n if n.ends_with("shulker_box") => 27,
        // Chests, trapped ones and copper ones in every state.
        n if n == "chest" || n.ends_with("_chest") => {
            if double { 54 } else { 27 }
        }
        _ => return None,
    })
}

pub fn is_chest(block: &str) -> bool {
    size_of(block, true) == Some(54)
}

pub fn block_id(host: &dyn ClientHost, level: LevelRef, pos: Pos) -> Option<String> {
    level.block(host, pos).map(|b| b.id(host).to_string())
}

/// The other half of the chest at `pos`, and whether `pos` is the half with the first 27 slots.
fn other_half(host: &dyn ClientHost, level: LevelRef, pos: Pos) -> Option<(Pos, bool)> {
    let kind = level.block_property(host, pos, "type")?;
    let facing = level.block_property(host, pos, "facing")?;
    half_of(pos, &kind, &facing)
}

/// `ChestBlock.getConnectedDirection`: a left half joins clockwise of where it faces, a right one
/// the other way. The right half holds the first slots.
fn half_of(pos: Pos, kind: &str, facing: &str) -> Option<(Pos, bool)> {
    let clockwise = match facing {
        "north" => [1, 0],
        "east" => [0, 1],
        "south" => [-1, 0],
        "west" => [0, -1],
        _ => return None,
    };
    let sign = match kind {
        "left" => 1,
        "right" => -1,
        _ => return None,
    };
    Some(([pos[0] + clockwise[0] * sign, pos[1], pos[2] + clockwise[1] * sign], kind == "right"))
}

/// A container block as the bank names it.
#[derive(Clone, Debug, PartialEq)]
pub struct Container {
    pub block: String,
    pub pos: Pos,
    pub others: Vec<Pos>,
    pub first: Option<Pos>,
    pub size: usize,
}

pub fn container_at(host: &dyn ClientHost, level: LevelRef, pos: Pos) -> Option<Container> {
    let block = block_id(host, level, pos)?;
    let half = if is_chest(&block) { other_half(host, level, pos) } else { None };
    let size = size_of(&block, half.is_some())?;
    Some(match half {
        Some((other, right)) => {
            let (root, rest) = if as_long(pos) <= as_long(other) { (pos, other) } else { (other, pos) };
            Container { block, pos: root, others: vec![rest], first: Some(if right { pos } else { other }), size }
        }
        None => Container { block, pos, others: Vec::new(), first: None, size },
    })
}

/// The first `count` slots of the menu; None when the menu is gone.
pub fn read_slots(host: &dyn ClientHost, menu: MenuRef, count: usize) -> Option<Vec<Option<ItemStack>>> {
    (0..count).map(|i| menu.slot(host, i)).collect()
}

pub fn portable(host: &dyn ClientHost, stacks: &[Option<ItemStack>]) -> Vec<Value> {
    stacks
        .iter()
        .enumerate()
        .filter_map(|(n, s)| item::portable(n, &s.as_ref()?.to_nbt(host)?))
        .collect()
}

/// Whether the menu is the player's own inventory (it has the armour and off hand slots).
pub fn is_inventory(kinds: &[MenuSlotKind]) -> bool {
    kinds.iter().any(|k| matches!(k, MenuSlotKind::Player(36..)))
}

/// How many slots come before the player's 36, if a menu of `slots` can be a container of `size`.
pub fn fits(slots: usize, size: usize, block: &str) -> bool {
    // A crafter has its preview slot after the player's.
    let extra = usize::from(block.ends_with("crafter"));
    // Servers give bigger ender chests to some players.
    slots == size + 36 + extra || (block.ends_with("ender_chest") && slots > 36 && slots <= 90 && slots % 9 == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn containers() {
        assert_eq!(size_of("minecraft:chest", true), Some(54));
        assert_eq!(size_of("minecraft:waxed_oxidized_copper_chest", false), Some(27));
        assert_eq!(size_of("minecraft:red_shulker_box", false), Some(27));
        assert_eq!(size_of("minecraft:stone", false), None);
        assert!(!is_chest("minecraft:ender_chest") && !is_chest("minecraft:barrel"));
        assert!(fits(63, 27, "minecraft:chest") && !fits(90, 27, "minecraft:chest"));
        assert!(fits(46, 9, "minecraft:crafter") && fits(90, 27, "minecraft:ender_chest"));
    }

    #[test]
    fn halves_point_at_each_other() {
        for facing in ["north", "east", "south", "west"] {
            let (b, right) = half_of([0, 0, 0], "left", facing).unwrap();
            assert!(!right);
            assert_eq!(half_of(b, "right", facing).unwrap(), ([0, 0, 0], true));
        }
        assert!(half_of([0, 0, 0], "single", "north").is_none());
    }
}
