# ASX status against the Track A plan

This page compares the ASX resources with every Track A item (A1 to A7) and the test list. Each line is one of:

- **Done**: built, with headless tests.
- **Partial**: some of it is built; the line says what is missing.
- **Missing**: nothing built yet.

In-game checks are listed in [ASX_INGAME_PASS.md](ASX_INGAME_PASS.md).

## Placeholder locations

Each is one line in its config. Interaction points only: nobody is moved to them.

| Place | Config | Where now | Status |
|---|---|---|---|
| Police station (armory) | `asx-shops` `police_armory` | The platform's surveyed Downtown Patrol Point | Surveyed spot, but no station building yet |
| Police locker | `asx-society` `stashes.police` | 4 m from the armory | Placeholder |
| EMS supply room | `asx-society` `stashes.ambulance` | 6 m north of the Harbor Medical desk | Placeholder |
| Pharmacy | `asx-shops` `harbor_pharmacy` | The platform's surveyed Harbor Depot spot | Surveyed spot |
| Electronics store | `asx-shops` `harbor_electronics` | The platform's surveyed Harbor Central Garage spot | Surveyed spot |
| Fishing spot | `asx-gathering` `fishing.spots` | 15 m south of Truck Route | Placeholder, needs water |
| Quarry | `asx-gathering` `mining.spots` | 15 m east of Roadworks | Placeholder |
| Home interiors | `asx-housing` | The building entrance | Placeholder room; instancing works |

## Engine tasks ASX waits on

These features are built and tested against stand-in natives. They switch on by themselves once the engine has them; until then they say "not available on this server yet".

| Engine task | What it adds | ASX features waiting |
|---|---|---|
| T-016 | Server event for shots fired (assumed name `americasm:shotFired`, set in `ASX.SHOT_EVENT`) | Item ammo, weapon wear, shots-fired police calls |
| T-017 | `SetPedIntoVehicle`, `TaskLeaveVehicle` on the server | Police `/seat` and `/unseat` |
| T-018 | Vehicle engine/body health, dirt, `SetVehicleFixed` | asx-mechanic: repair, clean, inspect, repair kits |

## Build order for the gaps

Highest player impact first. A player notices a missing job at once, and a missing compat helper much later.

Before building a gap, check whether the game or a bundled `americasm-*` resource already does it, and connect to that instead of building a second copy.

| # | Gap | Area |
|---|---|---|
| 1 | ~~Police: cuff, escort, search, fines, jail, dispatch, MDT~~ done | A5 |
| 2 | ~~EMS: heal, revive, hospital check-in, medical bills~~ done | A5 |
| 3 | ~~Mechanic~~ built in asx-mechanic; waiting on T-018 | A5 |
| 4 | ~~Ground drops, glovebox, weapon as item, item ammo, durability~~ done; ammo and wear waiting on T-016 | A3 |
| 5 | ~~Trucking, taxi fares, taxi meter, fishing, mining~~ done (fishing and mining at placeholder spots) | A5 |
| 6 | ~~Pharmacy, electronics, police armory and station, company stash points~~ done (some at placeholder spots) | A3, A4 |
| 7 | ~~Housing wardrobe and instanced interiors~~ done; a real interior needs a room stood on in game | A6 |
| 8 | ~~Torture tests: spam and disconnect mid-transfer~~ done | Tests |
| 9 | ~~More ESX helpers, C# docs, multichar details and tests~~ done | A7, A2 |

## A1. asx-core

| Item | State | Notes |
|---|---|---|
| Player lookup (by id, identifier, filter) | Done | |
| Player object: ids, accounts, job, group, metadata | Done | cash, bank, black_money; job with grade, salary and duty |
| Hunger, thirst, stress | Partial | Stored in metadata. Nothing lowers them over time and food does not refill them. |
| Server authority, number guards, atomic writes, audit | Done | core.test.lua |
| Callbacks, commands, usable items | Done | |
| Save on interval, drop and shutdown; no carry-over | Done | Reconnect passed 4/4 in game |

## A2. asx-multichar and asx-identity

| Item | State | Notes |
|---|---|---|
| Up to 4 slots, configurable | Done | |
| Select, create and delete with typed confirmation | Done | |
| Slot cards: name, job, money | Done | |
| Slot cards: playtime, last location | Done | "Last seen 2 h ago · Harbor Medical": the nearest named place (asx-core `places`, all surveyed) within 60 m of the saved position |
| Identity form with checks, handoff to creator and spawn | Done | flow.test.lua, busy.test.lua |
| asx-multichar headless tests | Done | multichar.test.lua. It found that selection never got its own world: asx-multichar and asx-core lacked the routing-bucket capability, and the bucket call failed silently. Fixed. |

## A3. asx-inventory and asx-shops

| Item | State | Notes |
|---|---|---|
| Slot and weight engine, item registry, stacking | Done | |
| Item icons (inventory, hotbar, shops) | Done | Lucide (ISC) 24x24 outline SVGs vendored in `resources/asx-inventory/ui/icons/` (`package.svg` fallback), single canonical mapping in `shared/items.lua` sent from Lua to inventory and shop UIs, tinted via CSS mask/`currentColor`. Server-owner overrides will use the shared `item_icons_dir` server-served folder once `T-026` merges. `icons.test.lua` |
| Metadata (serial, label) | Done | Every weapon item gets its own serial when it is made |
| Durability | Waiting on T-016 | Built: each shot wears the weapon by `wearPerShot` (0.1% for the pistol); a worn-out weapon is not armed. Switches on at the engine's first shot report. waiting_on_engine.test.lua with stand-in shot reports |
| Pockets and 1–5 hotbar | Done | Keys 1–5 |
| Split | Done | |
| Stashes, society and property containers | Done | |
| Trunk | Done | K key |
| Glovebox | Done | `K` from a seat. Not covered headless: the test harness cannot seat a player |
| Ground drops with expiry | Done | inventory_drops.test.lua. The 15-minute expiry itself is not covered headless (the test cannot wait that long); removal of emptied drops is |
| Food that goes off | Done | Food has a shelf life (`shelfLife` in `shared/items.lua`); the screen shows how long it keeps. Food that has gone off is thrown away instead of eaten. Stacks of the same food keep the soonest expiry. inventory_food_props.test.lua |
| Restaurant food (burger, hot dog, pizza, donut, ice cream, soda) | Partial | Items, expiry and eating are done. Buying at the game's own restaurants does not put them in the pockets yet: that needs the engine to report the purchase |
| Props set down from the pockets | Partial | Using a prop item stands it 1.2 m in front of the player; its owner picks it up with `G`. Kept in `asx_placed` across restarts. The prop model names are not confirmed in game yet |
| Weapon as item: wheel sync, remove on drop | Done | The game weapon is given while the item is in the pockets and taken away when it leaves them; synced on character load. inventory_drops.test.lua |
| Weapon ammo as items | Waiting on T-016 | Built: the gun is armed with the rounds in the pockets and each shot uses one; no rounds, no gun. Until shots are reported weapons get the platform's default ammo |
| Atomic locks and SQL transactions | Done | Spam test in inventory.test.lua |
| Disconnect-mid-transfer test | Done | asx-integration torture.test.lua: bursts of moves in flight from the client, both directions, logout and disconnect mid-burst; memory and database must agree and hold the same total |
| Shops: 24/7, hardware, gun store with license | Done | |
| Shops: pharmacy, job armories | Done | Pharmacy at Harbor Medical; police armory at Roadworks, paid from the company account and refunded when the items do not fit. shops.test.lua |
| Shops: electronics | Done | Harbor Electronics at the platform's surveyed Harbor Central Garage spot. shops.test.lua |

## A4. asx-banking, asx-billing and asx-society

| Item | State | Notes |
|---|---|---|
| Bank and ATM: balance, deposit, withdraw, transfer, paged history | Done | |
| Company account tab for bosses | Done | |
| Invoices: send, pay, decline, cancel, into company account | Done | |
| Overdue tracking | Done | |
| Boss menu: vault, wages, hire nearby, promote, demote, fire | Done | |
| Shared company stash or armory | Done | Staff on duty open company storage at their stash point (police at Roadworks, EMS at Harbor Medical); it closes when they walk away. society.test.lua |

## A5. Jobs

| Item | State | Notes |
|---|---|---|
| Duty toggle and duty permissions | Done | jobs.test.lua |
| Delivery route | Done | |
| Police: armory | Done | asx-shops `police_armory` |
| Police: patrol garage | Partial | Done server-side and covered by tests: on-duty police take a temporary service vehicle (police, cruiser) from the Downtown Patrol Garage; untested in game, and the garage screen does not list service vehicles yet |
| Police: cuff, escort, search | Done | asx-police, police.test.lua |
| Police: seat in vehicle | Waiting on T-017 | Built: `/seat` puts the cuffed person in a rear seat of the nearest car through `SetPedIntoVehicle`, `/unseat` takes them out through `TaskLeaveVehicle`. Without the natives both say it is not available. Tested with stand-ins |
| Police: fines | Done | `/fine`: a company bill into the police account |
| Police: jail | Done | Kept across reconnects; cell spot still to check in game |
| Police: dispatch alerts | Done | `/911`, `/backup`, the `Alert` export for other resources and `RecentCalls`. Automatic shots-fired calls (one per shooter per minute, never for officers on duty) wait on T-016; tested with stand-in shot reports |
| Police: MDT (citizen lookup, warrants, plate check, reports) | Done | F9 |
| EMS: downed state and distress when downed | Done by the platform | americasm-death-respawn downs the player, sends the distress ping to everyone holding `medical.revive`, and handles respawn at the hospital. asx-jobs gives on-duty ambulance staff that permission. |
| EMS: revive, heal, stabilize | Done | `/treat` in asx-ems: revives through the platform or heals, and bills. Heal success is not covered headless: the test harness cannot hurt a player |
| EMS: hospital check-in, medical bills | Done | asx-ems, ems.test.lua |
| EMS: ambulance garage | Partial | Same job garage system at the EMS check-in point (ambulance); untested in game, and the garage screen does not list service vehicles yet |
| Mechanic: repair, clean, inspect | Waiting on T-018 | Built in asx-mechanic: `/repair` (uses a repair kit), `/clean`, `/inspect`, and a repair kit anyone can use to get a broken engine running. Without the natives each says it is not available and a used kit goes back. Tested with stand-ins. Saving health to asx_vehicles comes once the natives exist |
| Mechanic: tow, invoices | Partial | Invoices work through billing; towing is the police impound in asx-garages |
| Trucking, taxi fares | Done | Route jobs in asx-jobs, jobs.test.lua. Paying on arrival in a vehicle is not covered headless: the test harness cannot seat a player |
| Taxi meter for player passengers | Done | `asx-jobs`, `taxi_meter.test.lua`. Server-authoritative fare from taxi rates (`base + distance + running time`), live HUD shown to driver and seated passengers (`GetPlayerVehicle`), driver-only controls (`F5` / `/taximeter`), billed via `asx-billing` on stop. |
| Fishing, mining | Done, placeholder spots | asx-gathering: a rod or pickaxe (hardware store), a timed try kept by the server, random catch, buyer at the spot. The rod is the game's own fishing rod. Both spots are PLACEHOLDERS about 15 m from surveyed spots; move them in `ASXGatheringConfig`. gathering.test.lua |

## A6. asx-vehicles, asx-garages and asx-housing

| Item | State | Notes |
|---|---|---|
| Owned cars in SQL (plate, model, mods, fuel, health, state) | Done | |
| Public garages, impound with fee | Done | |
| Lock, unlock and shared keys | Done | |
| Fuel use and gas station refuel | Left to the game | The game has its own fuel and gas stations. ASX does not read or restore fuel yet; `asx_vehicles.fuel` keeps its stored value. Client scripts can now do it with `GetVehicleFuelLevel` and `SetVehicleFuelLevel` (percent). The Fuel Can sold at the hardware store is the game's own gas can (spec 0xA2FB1CAE); whether it refuels in MP needs an in-game check. |
| Apartments and buyable homes, storage, shared keys | Done | |
| Instanced interiors (routing buckets) | Done, placeholder room | "Go inside" puts the player in a world of the home's own (one routing bucket per unit); key holders join the same one; `/leave`, logout or a drop take them out. No interior has been stood on yet, so players stay at the entrance (placeholder). housing.test.lua |
| Wardrobe | Done | Inside a home: `/outfits`, `/outfit save|wear|delete <name>`, up to 10 per character. An outfit changes clothes only, never the model. housing.test.lua |

## A7. asx-compat-esx and the starter pack

| Item | State | Notes |
|---|---|---|
| getSharedObject, player lookups, callbacks, commands, usable items, events | Done | esx.test.lua |
| xPlayer money, accounts, items, job, group, metadata, coords | Done | |
| xPlayer weapons, setCoords, kick, setName; ESX.GetItemLabel, ESX.SavePlayer | Done | Weapons are items, rounds are the ammo item. esx_items.test.lua |
| Starter pack: server.toml, schema, seeded data, quick start | Done | |
| C# developer docs in ASX_API.md | Done, compile-checked | "From C#" in ASX_API.md: trust, export return shapes, events, a worked example that compiles. No C# resource has run against ASX yet: the test tool runs Lua only |

## Test list

| Check | State |
|---|---|
| Money math, overflow and negative refusal, rollback | Done |
| Inventory limits, stacking, concurrent spam | Done |
| Durability | Covered with stand-in shot reports (waiting_on_engine.test.lua) |
| Disconnect mid-transfer | Done (torture.test.lua) |
| Multichar create, select, delete, switch | Done (multichar.test.lua) |
| Job grades, wages, billing, garage states | Done |
| ESX parity | Done for the current surface |
| Idle tick cost of every asx-* resource | Measured 2026-12-14 with `--profile 100` after each suite, on a loaded PC: no watchdog warnings in any resource. Most server resources run on 1 of the 100 idle ticks. That one tick is 0.2-0.75 ms (highest: asx-banking 0.39-0.75 ms over 3 runs, asx-garages 0.52 ms, asx-billing 0.32-0.43 ms) and comes from work left over from the test, not from a timer: asx-banking has no thread. Busiest every-tick costs: asx-core server 45-145 µs, client resources under 40 µs. Memory 0.1-0.5 MiB each. |
| Repeat runs for flakes | 3 full runs of all 17 suites, 51 of 51 passed (2026-12-14, other builds using the CPU at the same time) |
