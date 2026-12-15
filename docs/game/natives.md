# Game natives (build b99f876b)

This page covers what is known about the game's own script natives on build 1.0.2.1 (`b99f876b`): how the script VM calls them, how to recognize a handler and which ones have names so far. AmericasM's scripting functions for resources are a different thing. Those are in the [Lua API reference](../AMERICASM_LUA_API.md).

## How the VM calls a native

| Fact | How it was found |
| --- | --- |
| The script interpreter is `scr_thread_run` (RVA `0x3de2550`, about 0x7600 bytes long). Every native call goes through one place: `script_vm_native_dispatch_site`, which is `lea rcx, [rsp+0xa8]; vzeroupper; call r15`. `native_invoker.rs` hooks it. | Pattern, disassembly, and a hook on a handler that named its caller |
| The `NATIVE` opcode has three operands: a `u32` handler offset, a `u8` argument count and a `u8` return count. The VM adds the image base (kept in a global) to the offset and calls the result. So a loaded script holds handler RVAs, which are resolved from hashes when the script loads. | Disassembly of the opcode |
| The handler gets one argument in `rcx`, a call context that the VM builds on its stack (see the next table). | Disassembly of the opcode |
| Each handler carries its own 64-bit hash in its code. Called with a negative argument count, a handler writes that hash to `[args]` and returns (`mov rcx, imm64; mov [rax], rcx`). `native_invoker.rs` reads the hash from the prologue to check a handler before calling it. | Disassembly. The hashes AmericasM uses all match. |
| No table maps hashes to handlers in the image. No code or data holds a handler's address, as a pointer or as a 32-bit RVA; only `.pdata` covers them. The game probably builds the map at start-up by asking each handler for its hash, from a list that hasn't been found yet. | Static search of the whole image |
| AmericasM builds the map itself at attach (`native_table.rs`): it walks `.pdata` and keeps every function in an executable section whose first 0x200 bytes write `48 B9 <hash> 48 89 08`. On b99f876b this finds 6837 natives in about 0.3 s (2 hashes claimed twice are left out). Client scripts call them with `InvokeNative` and friends. | Live run: `native_table natives=6837 ambiguous=2 functions=299257` |

### The call context

The VM fills the context this way just before the call:

| Offset | Size | Value |
| --- | --- | --- |
| `+0x00` | 8 | Pointer to the arguments: 8-byte slots on the script stack, `stack_top - argc * 8` |
| `+0x08` | 8 | Pointer to the return slot (the stack top), or null when the return count is 0 |
| `+0x10` | 4 | Argument count |
| `+0x14` | 4 | Return count. The VM reads it back after the call. |

Found in the disassembly of the `NATIVE` opcode, just before `script_vm_native_dispatch_site`: `[rsp+0xa8]` gets the argument pointer, `[rsp+0xb0]` the return pointer, `[rsp+0xb8]` the argument count and `[rsp+0xbc]` the return count. Native calls built with this layout worked in a game test: `REQUEST_MODEL` was called with a model name, and the model loaded.

> [!NOTE]
> `NativeCallContext` in `crates/americasm-client-asi/src/native_invoker.rs` follows this layout: arguments at `+0x00`, return pointer at `+0x08`, argument count at `+0x10` and return count at `+0x14`. Earlier versions had the return pointer at `+0x00` and the arguments at `+0x10`, so handlers read their arguments from the wrong place.

## Handlers

There are 6851 handlers. They sit in twelve blocks of code; a gap of more than 0x4000 bytes starts a new block. Each block is probably one or more namespace source files. Each handler calls a wrapper that sits just after its block, so a block plus the wrapper block that follows it looks like one namespace file.

| Block starts at | Handlers | Probable namespace, and what is known |
| --- | ---: | --- |
| `0x2b78a20` | 28 | |
| `0x3c04080` | 925 | |
| `0x3ccd530` | 558 | |
| `0x3e82440` | 682 | MISC (weather). MetaPed equip and remove and the inventory tree are here too. |
| `0x445c500` | 614 | ENTITY and OBJECT (health, object create, `REQUEST_MODEL`, world streaming) |
| `0x44bbcb0` | 674 | HUD and map: blips, popups, map reveal |
| `0x44fba00` | 696 | |
| `0x4a7e1c0` | 1042 | Weapons (`SET_CURRENT_PED_WEAPON`, item in hands) |
| `0x4bc60c0` | 824 | Holds a health setter |
| `0x4bf0670` | 406 | PED and TASK (`CREATE_PED`, leave vehicle) |
| `0x4c12450` | 254 | NETWORK or PLAYER (respawn) |
| `0x4d01ee0` | 31 | |

The namespaces are guesses, made from the handlers named below.

## Named handlers

The hashes differ from GTA V's, so names can't be taken from GTA V lists. A handler gets a name by tracing which engine function it reaches: from a function the client already uses (health, blips, ped create), find the handlers that call it within 2 to 4 calls. A name in the table is an exact match only where the "How" column says so.

| Hash | Handler RVA | Probable native | How |
| --- | --- | --- | --- |
| `0x9db903cf05d701c5` | `0x4461060` | `REQUEST_MODEL` (takes the model's name) | Called in a game test. The model loaded. |
| `0x098b4fcd5ac5bbc7` | `0x4462b80` | Enable world streaming | Used by `boot_spawn.rs` |
| `0xab6883f352096d4d` | `0x4a8eca0` | `SET_CURRENT_PED_WEAPON` | Used by AmericasM |
| `0x650f4a03c4c6f56c` | `0x4a82850` | Is item in hands | Used by AmericasM |
| `0x33e80177b03da5b6` | `0x3e82a30` | MetaPed equip item | [RAGE9 spec](../kerosene_rage9_spec.md) |
| `0xd91aa37e72b91618` | `0x3e8f1d0` | MetaPed remove item | [RAGE9 spec](../kerosene_rage9_spec.md) |
| `0x5c09919cec2dcb5d` | `0x3e8a2d0` | Inventory: get inventory id | AmericasM |
| `0xe7a37576779202c1` | `0x3e8a200` | Inventory: GUID from item | AmericasM |
| `0x3b546f7668ff1710` | `0x3e8a4b0` | Inventory: get item | AmericasM |
| `0xd4c7c4bb3265b7a0` | `0x3e8a3f0` | Inventory: get child | AmericasM |
| `0x7ad89f2f8cbcee1d` | `0x3e89dc0` | Inventory: equip | AmericasM |
| `0xf35bc47a65ee8036` | `0x4463580` | `GET_ENTITY_HEALTH` | Reaches `entity_get_health` |
| `0x773266317275327c` | `0x4bd5680` | `SET_ENTITY_HEALTH` (or the ped variant) | Reaches `ped_set_health` |
| `0x15c345efbc2ed6f4` | `0x44bc1c0` | `ADD_BLIP_FOR_COORD`-like | Reaches `blip_mgr_alloc_and_create` |
| `0x62918ced7cbc0752` | `0x44bc5b0` | `REMOVE_BLIP` | Reaches `blip_mgr_remove_by_handle` |
| `0x665c250f429d2678` | `0x44bc350` | Set the blip's style (`SET_BLIP_SPRITE`-like) | Reaches `blip_set_style` |
| `0x40e921d099d2c9b5`, `0xc2873e904fa62842` | `0x44bc2f0`, `0x44bc550` | Add and remove a blip style (modifier) | Reach the style list add (`0xc1bb10`) and remove (`0x17f70e0`) |
| `0x1dc2b631b0098b0a` | `0x44c28c0` | `SET_BLIP_COORDS` | Helper `blip_set_coords`: the target's "move" slot |
| `0x684259fcdfe3ce68` | `0x44be560` | `GET_BLIP_COORDS` | Target's "place" slot into a vector |
| `0xbf7f4c4e327d05e8` | `0x44bdb20` | `DOES_BLIP_EXIST` | Script id pool check, then the handle lookup |
| `0x84d05da82c78bbe9`, `0xd46ffd61197283d9` | `0x44bce30`, `0x44bcdd0` | Set a blip's radius (one float, or two) | The target's radius slot |
| `0xddbb343e2839e45e`, `0x2dc925cbecf754d5`, `0xe43d4ba6f6c22a5c` | `0x44bc690`, `0x44c2920`, `0x44c2970` | Blip name from a label hash, from a string, from a player | Reach `blip_set_name` |
| `0xa880e58b7a250b3f`, `0x439336ff59a81362` | `0x44c2580`, `0x44c2c00` | Map or other blip clearers | Reach the blip remove |
| `0x01f6a4a5a6e8b0e5` | `0x3e920d0` | `SET_WEATHER_TYPE_*` | Reaches the weather setter |
| `0x44c88ed01f49e127` | `0x4bfaa50` | `TASK_LEAVE_VEHICLE` | Reaches `ped_set_out_of_vehicle` |
| `0x38a1a230beab4827` | `0x4c152f0` | `NETWORK_RESURRECT_LOCAL_PLAYER`-like | Reaches the respawn |
| `0xc66e5c39d8f38065` | `0x4bf31a0` | `CREATE_PED` | Reaches the ped create |
| `0x22eeef23623d1351`, `0x30732038b243cd3b` | `0x4461520`, `0x4461590` | `CREATE_OBJECT`, `CREATE_OBJECT_NO_OFFSET` | Reach `object_create_from_desc` |

Other handlers with a known area: in the HUD block, `0x44cc680` shows phone messages, `0x44c1d30` the ticker and `0x44c1970` hints (see [Feed ticker and hint](#feed-ticker-and-hint)), `0x44c2720` reveals the map and `0x44c36e0` turns a map layer on. `0x3e83890` (MISC) takes a bool and returns ids that keep going up.

`SET_MODEL_AS_NO_LONGER_NEEDED` is `0x4460770`. It passes a model info's key (`+0x60`) back into the same lookup that `REQUEST_MODEL` uses.

No native within four calls reaches the vehicle create (`vehicle_factory_create`) or the seat warp (`ped_warp_into_vehicle_seat`). Scripts probably reach them through queued or virtual calls.

The game's task natives take a 16-byte entity reference, not a plain handle. They give the task through `0x1a5f680`, with a script task id in `r8d`. Which of them is the jump or the climb is not known yet.

### Feed ticker and hint

The ticker (`0xdec439a6d9502cab`, `0x44c1d30`) and the hint (`0x808d0c83bece7ace`, `0x44c1970`) have the same shape. Found by disassembling the handlers and following their calls (static, on the b99f876b image); not yet called in a game test.

| Step | Ticker | Hint |
| --- | --- | --- |
| Handler: takes the HUD natives' lock (`0xaad44e0`, take `0x4b40`, release `0x4d9dab0`), reads one argument, `args[0]`, a pointer `p`, and returns a `u32` message id | `0x44c1d30` | `0x44c1970` |
| Wrapper (marks `p` in the script heap's dirty map, then calls the post) | `0x44f2310` | `0x5a40ef0` |
| Post: `type_info = [p]`, fields at `p+8`; gets the feed manager (`0x1390610`, `mov rax, [0x9e249b0]`), allocates the message (`0x4f97130`, `new(size)` 16-aligned), constructs it, sets `[msg+0x48]` to the type, posts it (`0x1ca1cd0`) | `0x44f2380`: size `0xc8`, type 12, constructor `0x23c08e0` | `0x1ce8b30`: size `0x68`, type 4, constructor `0x5ca74d0` |

So the argument is not a text label: `p` points at a typed script struct, `{ type info pointer, fields... }`. The constructors read each field by its name hash through the game's reflection (`[0x9e24db0]`, a manager whose method `+0x30` finds the structure of a type info: id at `+0x18`, parent at `+0x20`; `0x4034bb0` finds a member by hash and gives its offset). A field that is not found keeps its default. No type info for these structs is in the image's static data (the field hashes appear only in code), so they are built at run time, and a caller outside the script VM has none to pass.

The fields the constructors read (hash, then where it goes in the message):

| Message | Fields |
| --- | --- |
| Base (both, `0x58b8960`, from the parent type) | `0x9bf4bf46` int `+0x34` (passed to the feed's filter on post), `0xe2003103` float `+0x4c`, `0x861afd5e` int `+0x38`, `0xcd8687ca` int `+0x3c`, `0xbfd8ef0d` int `+0x40` |
| Ticker (`0x23c08e0`) | `0x0dad1543` int `+0x90`, `0x58658874` string `+0x98` (the text: the same key is the text of two other feed messages), `0xc2bb4dd7` int `+0xa0`, `0xb7df0fa2` string `+0xa8`, `0x43af5227` `+0x58`, `0x282a803f` `+0x60`, `0xdd4e6a88` int `+0x68`, `0x06eadf5b` 20 bytes `+0xb0` |
| Hint (`0x5ca74d0`) | `0xfe39c796` int `+0x58`, `0x83d27017` string `+0x60` (the text) |

A string field holds a text object; the constructor calls its virtual `+0x18` (with `1`) for a `const char*` and copies that with `0xc1b970` (`set(field, const char*)`: duplicates with the game's allocator, frees the old one). So the message keeps resolved text, not a label. `+0x4c` looks like a time in seconds: the feed's `ProcessQueue` (`0x225d420`) clamps it to `4.0` for type 11 messages.

The feed post (`0x1ca1cd0(manager, type, msg)`) checks the message against a filter (`0x225c3b0`, with `[msg+0x34]`); refused, it frees the message and returns 0. Otherwise it gives the message the next id (`[manager+0x1450]`, stored at `[msg+0x30]`) and pushes it on a lock-free queue at `manager+0x1418`. `ProcessQueue` later walks the pending list (`count [manager+0x143c]`, array `[manager+0x1440]`) and skips a message whose type bit is clear in `[manager+0x1454]`; `story_purge.rs` zeroes both for the story's messages.

`native_notify.rs` does what the post function does, with an empty type info (id 0, no parent: every lookup misses, every field keeps its default), then sets the text field and posts. The patterns are `native_notify_*` in `americasm-signatures.toml`: the two handlers (their patterns end in the hashes), and the post functions, checked at start-up to be the ones the handlers' wrappers call. The story purge keeps the pending messages whose id is one of ours, and while it does sets the type mask to the one the game had (remembered before the purge first zeroed it) with types 4 and 12 on: the purge zeroes the mask every frame, and `ProcessQueue` skips a message whose type bit is clear.

The phone message handler (`0x44cc680`) is different: it passes `[args[0]]` and `[args[0]+8]` (a `u32`) to `0x5915100`.

## Finding more

- Log the natives the game's own scripts call during play: hook `script_vm_native_dispatch_site` and record each handler, its arguments and how often it is called.
- Natives that take a ped or vehicle handle resolve it through the handle-to-pool code (see [engine facts](engine-facts.md#entities-and-handles)). The callers of that code are the entity natives.
- When a handler is named, add it here with its hash and the way it was found.

## Catalog of every native

[`native-catalog.tsv`](native-catalog.tsv) lists all 6834 handlers on b99f876b: hash, handler RVA, code size, and up to three hints.
- A **hint** is a named engine function (from `americasm-signatures.toml`) that the handler reaches within four calls, written as `name@depth`. Hints are listed rarest first, so the first one is the most telling.
- Helpers that more than 40 handlers share are skipped. So is the general allocator `native_notify_ui_alloc`.
- 1302 natives have at least one hint.
- **Checks against natives already named:** `SET_BLIP_COORDS` gets `blip_set_coords@1`, `SET_CURRENT_PED_WEAPON` gets `set_current_ped_weapon_core@1`, the add-blip native gets `blip_mgr_alloc_and_create@2`, and `GET_ENTITY_HEALTH` gets `entity_get_health@2`.

Any of them can be called from client Lua with `InvokeNative(hash, ...)`. A hint says what a native touches, not its name or its arguments.

| First hint | Natives | Probable area |
| --- | ---: | --- |
| `ped_comp_intelligence_get` | 161 | Ped AI and behaviour |
| `event_give_ped_task_ctor` | 140 | Ped tasks (`TASK_*`) |
| `entity_get_script_ref` | 65 | Entity handles |
| `veh_comp_seats_get` | 62 | Vehicle seats |
| `model_info_from_hash` | 51 | Models |
| `viewport_get_grc` | 48 | Camera and viewport |
| `ped_flags_comp_get` | 46 | Ped config flags |
| `ped_comp_motion_data` | 46 | Ped movement |
| `ped_get_anim_comp` | 38 | Animation |
| `physical_comp_by_id` | 32 | Physics |
| `ped_comp_weapon_get`, `weapon_manager_get` | 38 | Weapons |
| `veh_comp_siren_get`, `veh_comp_lights_get` | 36 | Sirens and lights |
| `veh_comp_damage_get`, `veh_comp_doors_get` | 34 | Vehicle damage and doors |
| `shape_probe_init_line`, `shape_probe_run` | 30 | Ray casts (shape tests) |
| `skel_get_bone_index` | 13 | Bones |
| `world_find_ground_z` | 8 | Ground height |

The catalog was made with a local research tool: it walks `.pdata`, decodes every handler with `iced-x86`, and follows direct calls. It is not part of the repo; rerunning it on a new build regenerates the file.
