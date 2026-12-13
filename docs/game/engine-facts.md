# Engine facts (build b99f876b)

These are facts about the game's memory and functions on build 1.0.2.1 (`b99f876b`), the build that [americasm-signatures.toml](../../americasm-signatures.toml) targets. Each one says how it was found. A fact marked **game test** was seen in a running game. **Static** means it was read in the disassembly and has not been checked in game yet.

Where a function or global has a pattern, the page gives the pattern name. Code should resolve it through the profile, never through a fixed address. Some facts have no pattern yet. For those the page gives the RVA, so you can find the code. Don't put that RVA in client code. Write a pattern for it first and check that it matches exactly once.

Struct offsets are not patterns. Keep each one as a named constant in code and note the build in a comment.

## Contents

- [Entities and handles](#entities-and-handles)
- [Objects (world props)](#objects-world-props)
- [Model infos and model keys](#model-infos-and-model-keys)
- [Peds: drawn or not](#peds-drawn-or-not)
- [Jump state](#jump-state)
- [Last-damage record (ECS component 26)](#last-damage-record-ecs-component-26)
- [Blip names](#blip-names)
- [Blip styles and setters](#blip-styles-and-setters)
- [Screen effects](#screen-effects)

## Entities and handles

| Fact | How it was found |
| --- | --- |
| An entity keeps its handle as a `u32` at `+0x9c` (`ENTITY_HANDLE_OFF` in `world_sync.rs`). This holds for peds, vehicles and objects. | Game test |
| A handle packs three fields: slot in the pool (bits 0-16, 17 bits), entity type (bits 17-21, 5 bits) and the slot's generation (bits 22-31, 10 bits). For example, an object handle `0x024814c8` is slot `0x14c8`, type 4, generation 9. | Static, from the game's handle check (RVA `0x44801f0`). Confirmed on handles read in a game test. |
| Each entity type has a pool. The pool header holds a pointer to one flags word per slot at `+0x28`, and the pool's "used" mask at `+0x30`. A handle is still valid while `(word >> 17) & 0x3ff` equals the handle's generation and `word & used == used`. Once the slot is freed or reused, the check fails, so a stale handle never reaches a recycled entity. | Static (same check). Used in a game test to see objects freed after a delete. |
| The pools are behind the globals `ped_pool`, `vehicle_pool` and `object_pool` (entity type 4). | Patterns. All match once. |

## Objects (world props)

`world_props.rs` makes replicated world props (`SpawnWorldProp`) as real engine objects, the same way the game makes its own:

1. `object_desc_init(desc, model_index, entity_type)` fills a creation description. It is 0xa0 bytes: rotation rows at `+0x00`, `+0x10` and `+0x20`, position at `+0x30`, model index at `+0x4c`, entity type at `+0x60` and population kind at `+0x8c`.
2. Set the population kind to 7. That is a script's own, which the game leaves alone. The default 0xd is ambient: it counts against a budget and the game removes it whenever it likes. Clear bit 0 of `+0x91`, as the game's own spawn does.
3. `object_create_from_desc(desc)` makes the object and returns it.
4. `ped_post_create(entity, 0, 0)` adds it to the world, the same call used for a new ped.

To remove one, call `object_delete(object, 1)`. With the second argument set, the object is taken apart at once: bit 0 of the object's `+0xb0` is set, and its slot goes on the list that the game frees from. Without it, the game may park the object in a ring of objects to reuse, and there it stays standing in the world. The game's `DELETE_OBJECT` native goes that way too.

| Fact | How it was found |
| --- | --- |
| Create through description, create and add to world: the object stands in the world and is drawn. | Game test |
| `object_delete(object, 0)` and the `DELETE_OBJECT` path can leave the object standing. `object_delete(object, 1)` removes it, and the game frees its pool slot soon after. | Game test |
| Bit `0x20` of `+0x34` does **not** tell you whether an object is drawn. Props in plain sight have it clear. (For peds it does, see below.) | Game test |
| A model that is not loaded yet took 3 to 4 s to load after a streaming request. Some models have no data and never load. | Game test |

## Model infos and model keys

| Fact | How it was found |
| --- | --- |
| A model's key is the **low 64 bits of MurmurHash3_x64_128 (seed 0) of its lower-case name**. It is not joaat. `metaped_wardrobe.rs` has `murmur3_x64_128_lo()`. Checks: `tempesta` = `0xC5DFEB180225A12A`, `coquette4` = `0x96F79E5E3405B7E9`, `sultan` = `0x17E47FD641C94862`. More in [the RAGE9 spec](../kerosene_rage9_spec.md#11-64-bit-model-key-formula-murmurhash3_x64_128-low-64-bits). | Matched against the keys of models in a live model pool (2026-12-12) |
| A model info keeps that key as a `u64` at `+0x60` (`MODEL_INFO_KEY` in `loco_archetype.rs`). Tools that report a 32-bit model hash show the low 32 bits of this key. | Game test (live pool) |
| `model_info_from_hash(key64, &index_out, skip_check)` finds a model info from its key and gives its index. | Pattern. Game test. |
| The model type is the low 3 bits of the byte at `+0x99`: 1 = object, 5 = vehicle, 6 = ped. 7 covers about 164k models and is probably map pieces. In `world_sync.rs` these are `MODEL_TYPE_VEHICLE`, `MODEL_TYPE_PED`, and in `world_props.rs` the type at `MODEL_INFO_TYPE_OFF`. | Counted in a live model pool: 764 vehicles, 3371 peds, 11846 type 1. Objects made from type 1 models in a game test. |
| `+0xa8` of a model info is non-null once the model's drawing is loaded. | Game test (object model loading) |
| joaat is still the hash for other things: text labels, weather names, UI apps, MetaPed categories, clip and weapon names. | Static and game tests |

## Peds: drawn or not

A ped that the game draws has `+0x33 == 1`, bit `0x20` set in `+0x34` and `+0x94 == 0x20`. A ped made too early, before the world around it has streamed in, or one made with a model the game never draws, has bit `0x20` of `+0x34` clear. That ped stays invisible, and the fix is to make it again. Checking `+0x34 & 0x20` about 5 s after creation is a reliable test for peds, but not for objects.

Found in a game test (other players' avatars, two games on one PC). One of the two player models on this build has characters that are never drawn (model flags `0x01403c17`).

## Jump state

Both values are `u32` fields of the ped's motion data object, which you get from `ped_comp_motion_data(handle)`:

| Offset | Value |
| --- | --- |
| `+0x1708` | 2 from one frame after the jump button until the landing frame, wind-up included. 0 otherwise. |
| `+0x1b8c` | 1 from the frame the feet leave the ground until the same landing frame. 0 otherwise. |

Found with a per-frame trace in a game test on 2026-12-13: five jumps, the same every time. The ped's height hardly shows a jump (about 0.15 m, sampled at a low frame rate), so these fields are the better signal.

Vaults and climbs fill an "action request" in the same object for a frame or two: flags at `+0x1b10`, conditions at `+0x1b28`, a variant at `+0x1b30`, a stage at `+0x1b38`, and the point it aims at (the top of the fence or ledge, x/y/z in world space) at `+0x1730`. Between actions these are zero, and a plain jump doesn't set them. `+0x1b48` (`i32`) is the kind of the last action, -1 before any. It stayed -1 through jumps, falls and respawns, so its values are not known yet. (Game test.)

A respawn puts the ped about 1.5 m up in one frame and lets it fall. Don't read that drop as a jump or a fall. (Game test.)

## Last-damage record (ECS component 26)

The ped's ECS component 26 (`0x1a`) keeps what last hurt it. It is reached through `ped_comp_stride`, `ped_comp_map` and `ped_comp_pools`, and read by `read_ped_ecs_damage_record` in `world_sync.rs`.

| Offset | Value |
| --- | --- |
| `+0x470` | `u32` entity handle of the source. `0x1ffff` (no slot) when nothing hurt the ped. The ped's own handle after a fatal fall. The attacker's handle otherwise. |
| `+0x4e8` | `u32` weapon spec hash of the cause. Empty after a scripted `health = 0` death. `0x4c9ef866` after a fatal fall, which is the spec hash of `weapon_fall` in the game's weapon data (see [weapons](weapons.md)). |

How it was found: by watching every component of the player's ped through deaths in game tests (fatal falls, scripted deaths, smaller falls). The component 51 death flag at `+0xbf4` (`PED_COMP_DEATH_FLAG_OFF`) was found the same way.

> [!NOTE]
> In AmericasM's held-health flow, the player's health is held, so the engine never kills them. With that flow on, a fatal fall leaves this record empty (game test, 2026-12-13). The record mostly helps with deaths that go through the game's own damage path.

## Blip names

| Fact | How it was found |
| --- | --- |
| The game's blip-name natives build a name value with `blip_name_value_make(&value, text, keep)`. The value is 16 bytes: a copy of the text at `+0` and its hash at `+8`. They hand it to `blip_set_name(blip, &value)`, which copies it, then free it with `blip_name_drop(&value)`. `engine_set_blip_name` in `world_sync.rs` does the same. | Static, from the blip natives next to "add a blip for a place". |
| A blip keeps its name in an object of its own, pointed to from `+0x130`. | Static. Logged as `name_obj` by the client. |
| `+0x14b` is a busy flag. `blip_set_name` reads it (`mov al, [rcx+0x14b]; cmp al, 1`). While it is 1, the name goes to the blip manager as a message and is set a little later, so `+0x130` can still be empty right after the call. | Static (the `blip_set_name` pattern covers this check) |
| Other blip fields: style record at `+0xe0`, scale (two floats, 1.0 by default) at `+0xe8`, four RGBA colour words at `+0xf0` (icons fill with the first two), handle at `+0x140`. The style hash `0xb10e6543` is a plain dot, the default, and `0x3ea0a440` is an arrow. | Game tests (blip colours, scale and styles) |

## Blip styles and setters

Found statically from the blip natives in the HUD block (see [natives](natives.md#named-handlers)): every handler that takes a blip calls a small helper in the wrapper block after the handlers, and those helpers reach the functions below. None of it is game-tested yet; the client's use of it is in `crates/americasm-client-asi/src/script_blips.rs`.

| Fact | How it was found |
| --- | --- |
| Script natives name a blip by its handle (`+0x140`). `blip_from_handle(handle)` (rva `0x15446d0`) turns it into the blip: it reads the blip manager global and calls the manager's lookup (rva `0xc1a850`). "Does a blip exist" (`0x20f47a0`) also checks the script id pool (type `0x10`) with the same number. | Static. About 25 natives reach the lookup within three calls (the `callers` tool). |
| A blip's icon comes from its *styles*: hashes kept as a list in the blip (capacity `+0x40`, count `+0x44`, array `+0x48`; the first one also at `+0x88`). Each hash is looked up in the style table (`blip_style_table_ptr`, `blip_style_lookup`); a style record's `+0x04` is its kind, and a new style replaces the one of the same kind. | Static, `0x2a56e30` (add a style) |
| `blip_set_style(blip, hash)` (rva `0x2a574d0`) drops all styles and adds this one. The native that calls it (handler `0x44bc350`, hash `0x665c250f429d2678`) is "set the blip's style". "Add a style" is `0xc1bb10` (handler `0x44bc2f0`, hash `0x40e921d099d2c9b5`), "remove a style" is `0x17f70e0` (handler `0x44bc550`, hash `0xc2873e904fa62842`). An unknown hash changes nothing (the lookup fails first). | Static |
| These setters check `+0x14b`: at 1 they change the blip at once, otherwise they post a message to the blip manager (a small object with the handle at `+0x08` and the hash at `+0x10`) and the change is made a little later. The per-frame blip update (`0x2a57410`) sets `+0x14b` to 2 while it runs, then 0. | Static |
| Style names are `BLIP_STYLE_*`, hashed with joaat. The game's text shows style icons inline with tags like `~BLIP_STYLE_GARAGE~`, which gives about 150 style names. `BLIP_STYLE_ENEMY`, `BLIP_STYLE_WAYPOINT` and `BLIP_STYLE_OBJECTIVE` also appear as constants in code. Plain icon names (`BLIP_AMBIENT_ATM`) are textures that styles use, not styles. | Static (text tables and a hash search of the image) |
| A blip's target (what it marks) is at `+0xb0`. Its vtable slot `0x28` writes the place to a vector; slot `0x60` moves it ("set the blip's place", `blip_set_coords`, rva `0x44ef2d0`, handler `0x44c28c0`, hash `0x1dc2b631b0098b0a`); slot `0x68` sets the radius (handlers `0x44bce30` with one float, `0x44bcdd0` with two). "Get the blip's place" is handler `0x44be560` (hash `0x684259fcdfe3ce68`). | Static |
| The game's "add a blip for a place" (handler `0x44bc1c0`, helper `0x44f8c50`) takes a style hash, a place, a radius and a flag. It builds a 0x50-byte target: vtable `vtable_blip_target_area` (rva `0x66247c0`), 0 at `+0x08`, `1 << 32` at `+0x10`, the flag at `+0x18`, the place at `+0x20`, the radius four times at `+0x30`, `0x168` at `+0x40` and 2 at `+0x42`. The 0x20-byte target (`vtable_blip_target_coord`) has no radius. | Static |
| `+0x10c` is a range (`f32`): the per-frame update compares it with `+0x108` and hides the blip beyond it in some views. Adding a style sets it to the largest its styles give; AmericasM's blip create sets `1e12`. `+0x11b` is a priority byte set the same way. | Static |
| No GPS route call was found among the natives that take a blip. | Static |

## Screen effects

The game's full-screen effects (post effects) run as a linked list. There is no pattern for these yet, so the RVAs below are for finding the code only.

| Fact | How it was found |
| --- | --- |
| The first running effect is at the global `0xab76268`. The next one is at `+0x108`, and the list ends at the address `0xab76270` itself. The game's own "find an effect by name" (`0x28e0010`) walks this list. It compares a `u32` name hash found three pointers deep from the effect's first field. | Static |
| In an effect: a time at `+0x1c`, set once the effect is told to stop. Strength (float) at `+0x20`. The group that plays it at `+0xec`; each part of the game uses its own group number. `+0x18` changes every frame. | Static, then game test |
| Code plays and stops an effect by hash and group, with the hash in `ecx` and the group in `edx`: play is `0xb2cb00`, stop is `0xb2c820`. Calls are queued and done at the next update. | Static |
| At death, from the first frame until the revive and never while alive: `0x27728287` `Player_HealthLow` and `0x27b86be7` `Player_HealthLowCritical` in group 0, fading in to full strength. Then `0xfaaf0283` followed by `0x36087935` in group `0xc`. The game lets the two low-health effects play only while the death flags of component 51 are set. It asks for them again every frame while the player stays dead, so stopping them once is not enough. | Game test (logging run, screen fully red) |
