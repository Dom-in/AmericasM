# Third-Party Notices

This project incorporates specifications, research notes, and catalog data derived from the following MIT-licensed third-party open-source software.

---

## ACDevkit/Kerosene

- **Repository:** https://github.com/ACDevkit/Kerosene (https://kerosene.gg)
- **License:** MIT License
- **Used for:** RAGE9 64-bit `MurmurHash3_x64_128` model key formula, vehicle/ped model catalog, MetaPed wardrobe item catalog and equip/remove/clear pipeline documentation, character looks pipeline, and body-shape/face-morph research notes (`docs/kerosene_rage9_spec.md`). The game-character list (`crates/americasm-proto/src/ped_catalog/table.rs`: model names and their groups) and the MetaPed clothing category names used to take a game character's own pieces off come from Kerosene's model list and category table; every listed model was then loaded as the player in game by AmericasM's own sweep.
- **Fuel natives:** the names and parameters of the three unnamed fuel natives in `tools/gen_named_natives.py` (`KNOWN_NAMES`), and the in-game readings in Kerosene's `research/vehicles/NOTES.md` (tank capacity and level in game units, fraction setter refills the tank).
- **Upstream Research Attribution (as noted in Kerosene's MIT-licensed source comments):** Kerosene's `bodyshape.cpp` notes that the underlying body-control store chain, setter, and bone lookup research originated with KLVS and Z-ROX, with Kerosene's implementation written independently under the MIT License with permission.

```text
MIT License

Copyright (c) 2026 ACDevkit and the Kerosene contributors (https://github.com/ACDevkit/Kerosene, https://kerosene.gg)

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## letilav0/VISE

- **Repository:** https://github.com/letilav0/VISE
- **License:** MIT License
- **Used for:** the fuel-tank layout and native behaviour described in VISE's `docs/re-deep/vehicle-physics-controls-1.0.2.1.md` (the getter sums every tank; the fraction setter rejects values outside 0..1; the minimum-fraction setter clamps and 1.0 keeps the tank full), which set the parameter types and the percent clamping of `GetVehicleFuelLevel`, `SetVehicleFuelLevel` and `SetVehicleMinFuelLevel`. Also the names, hashes and argument layouts of the car radio natives in `crates/americasm-client-asi/src/vehicle_radio.rs` (VISE's `docs/re-deep/explosions-radio-weapons-1.0.2.1.md`: stations are 32-bit name hashes, and `"OFF"` names a radio that is off). No code from VISE is included.

```text
MIT License

Copyright (c) 2026 letilav0

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## c4k3ss/GTA-VI-Spotify-Radio

- **Repository:** https://github.com/c4k3ss/GTA-VI-Spotify-Radio
- **License:** MIT License
- **Used for:**
  - the layout of the game's radio object on build 1.0.2.1 (where the game keeps it, its vtable, and the offsets of the current station, the player's vehicle, the on flag and a station's name hash) that `crates/americasm-client-asi/src/game_radio.rs` reads for `GetPlayerRadioState`;
  - the server's station on the radio wheel (`SetCustomRadioStation`) in `crates/americasm-client-asi/src/custom_radio/`: copying an idle station onto the wheel, its wheel row and name through the game's row scan and text lookup, the song text helpers, the station's picture on the wheel (a texture slot of our own answered only to the wheel's lookups), and playing a stream through the game's wave player in place of the station's carrier song. `patch.rs`, `station.rs`, `icon.rs` and `mixer.rs` there are adapted from that project's `hook.rs`, `setup.rs`, `icon.rs`, `songs.rs` and `inject.rs`; the game addresses and offsets come from it.

```text
MIT License

Copyright (c) 2026 c4k3ss

Permission is hereby granted, free of charge, to any person obtaining a copy
of this software and associated documentation files (the "Software"), to deal
in the Software without restriction, including without limitation the rights
to use, copy, modify, merge, publish, distribute, sublicense, and/or sell
copies of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be included in all
copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR
IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY,
FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT. IN NO EVENT SHALL THE
AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER
LIABILITY, WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER DEALINGS IN THE
SOFTWARE.
```

---

## Geckomacabre/vimp and ReVIved-MP (research reference only)

- **Repositories:** https://github.com/Geckomacabre/vimp (commit `c4a47fe`, GPL-3.0), which credits ReVIved-MP (DerpyLeader) for several findings.
- **Used for:** published engine facts for the same game build (function addresses and their first bytes, component lookup slots, the 100-entry new-vehicle table) and multiplayer behaviour ideas: removing cars that block a remote car's spawn, waiting while the game's new-vehicle table fills, height rules for remote players (jumps, roofs), and component checks before calls on far peds.
- **No source code from either project is included.** Every address was checked against our own copy of the game before use, and all code here was written independently.

---

## GTA VI NativeDB (ScriptHook VI)

- **Source:** GTA VI NativeDB from [ScriptHook VI](https://github.com/modpapi/scripthook-vi) (`nativedb/db/1794606036/natives.json`), licensed under [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/).
- **Used for:** the native names, hashes and parameter types in `resources/americasm-compat-fivem/client/natives_named.lua`, generated by `tools/gen_named_natives.py`. Changed: names turned into FiveM style (PascalCase), types reduced to one-letter codes, and natives without a name or with unsized pointer parameters left out. No code from that repository is included.

## Lucide icons

- **Repository:** https://github.com/lucide-icons/lucide (https://lucide.dev)
- **License:** ISC License; the icons Lucide took over from Feather are also under the MIT License (Copyright (c) 2013-present Cole Bemis).
- **Used for:** the item icons in `resources/asx-inventory/ui/icons/`, copied unchanged as SVG files. The full license text, including the list of Feather-derived icons, ships beside them in `resources/asx-inventory/ui/icons/LICENSE`.

```text
ISC License

Copyright (c) 2026 Lucide Icons and Contributors

Permission to use, copy, modify, and/or distribute this software for any
purpose with or without fee is hereby granted, provided that the above
copyright notice and this permission notice appear in all copies.

THE SOFTWARE IS PROVIDED "AS IS" AND THE AUTHOR DISCLAIMS ALL WARRANTIES
WITH REGARD TO THIS SOFTWARE INCLUDING ALL IMPLIED WARRANTIES OF
MERCHANTABILITY AND FITNESS. IN NO EVENT SHALL THE AUTHOR BE LIABLE FOR
ANY SPECIAL, DIRECT, INDIRECT, OR CONSEQUENTIAL DAMAGES OR ANY DAMAGES
WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS, WHETHER IN AN
ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION, ARISING OUT OF
OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THIS SOFTWARE.
```
