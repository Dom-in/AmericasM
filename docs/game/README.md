# Game reference

Notes on the game itself, build 1.0.2.1 (`b99f876b`), for people who work on the client or write resources that use game data. Each fact says how it was found.

| Page | What it covers |
| --- | --- |
| [Engine facts](engine-facts.md) | Entity handles and pools, world props, model infos and keys, ped drawn flags, jump state, the last-damage record, blip names, screen effects |
| [Natives](natives.md) | How the script VM calls a native, the call context, handler blocks and the handlers named so far |
| [Vehicles](vehicles.md) | 328 vehicle models with model keys and display names |
| [Weapons](weapons.md) | Weapon specs with hashes, display names, groups and damage, plus the damage causes |

Other game data already in the repository:

| Data | Where |
| --- | --- |
| Ped models (2176 that load as the player, with groups, gender and outfit counts) | `crates/americasm-proto/src/ped_catalog/table.rs` |
| Weapon items by group, GTA V aliases, handheld items | `crates/americasm-proto/src/game_weapons.rs` |
| MetaPed wardrobe items (4352) and categories | `crates/americasm-client-asi/src/metaped_wardrobe.rs`, `wardrobe_full.rs` |
| Model key and joaat formulas, MetaPed equip pipeline | [RAGE9 spec](../kerosene_rage9_spec.md) |
| Byte patterns for every engine function the client uses | [americasm-signatures.toml](../../americasm-signatures.toml), see [Host integration](../HOST_INTEGRATION.md) |

Blip sprites and HUD colours don't have named tables yet. The game looks blip styles up by hash at run time. The HUD colour table (`data/ui/loose/main_colortable`) holds hash and RGBA pairs, but the names of those hashes aren't known yet.
