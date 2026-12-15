# ASX API reference

Every export, event, command and key of the ASX resources. The export tables come straight from each
resource's `resource.toml`, so the manifest is the source of truth when the two disagree.

## How to call ASX

From another resource, import the ASX helpers and call through them:

```toml
[imports]
shared = ["@americasm-lib/init.lua", "@asx-core/shared/config.lua", "@asx-core/imports.lua"]
```

```lua
local xPlayer = ASX.GetPlayerFromId(source)
local ok, err = ASX.core("RemoveMoney", source, "bank", 250, "Parking ticket")
if not ok then
    -- err is a short reason such as "insufficient funds" or "busy"
end
```

- **One value per export.** Exports that change something return `{ ok, value, error }`.
  `ASX.core(name, ...)` turns that back into `ok, value` or `false, error`. For other ASX resources,
  read `.ok`, `.value` and `.error` yourself.
- **`busy` means nothing was written.** Each resource may make 8 database calls per server tick, and
  every caller of a resource shares that resource's budget. Retry on the next tick.
- **Who may change things.** Exports marked *asx-\* only* accept calls from `asx-*` resources and from
  the names in `ASXConfig.trustedResources` (`resources/asx-core/shared/config.lua`). Reads are open.
- **Never trust the client.** Callbacks re-check the player, the place, the distance, the amount and
  the rank on the server. Copy that pattern in your own resources.

## asx-core

ASX roleplay framework core: players, characters, accounts, jobs, groups, metadata, callbacks, commands, usable items and transactional persistence.

Depends on: `americasm-mysql`, `americasm-lib`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `SchemaState` | none | `table` | Migration status: { status, version, latest, error }. |
| `SchemaSelfTest` | none | `boolean` | Starts the schema constraint self-test once the schema is ready; false while one runs. |
| `SchemaSelfTestResult` | none | `table?` | Result of the last schema self-test: { ok, checks, failures }. |
| `IsReady` | none | `boolean` | True once the schema is migrated and jobs are seeded. |
| `GetPlayerData` | `src: integer` | `table?` | The loaded character of a player as plain data. |
| `GetPlayerByCitizenId` | `citizenid: string` | `table?` | Player data of an online character. |
| `GetPlayerByIdentifier` | `identifier: string` | `table?` | Player data of the online character of an identity. |
| `GetPlayers` | `key?: string`, `value?: any` | `table[]` | Loaded players, optionally filtered ("job", "police"). |
| `IsPlayerLoaded` | `src: integer` | `boolean` | True while the player has a character loaded. |
| `GetMoney` | `src: integer`, `account: string` | `integer?` | Balance of cash, bank or black_money. |
| `AddMoney` | `src: integer`, `account: string`, `amount: integer`, `reason?: string` | `boolean, integer|string` | Credits an account in one transaction with ledger and audit. |
| `RemoveMoney` | `src: integer`, `account: string`, `amount: integer`, `reason?: string` | `boolean, integer|string` | Debits an account; refuses overdrafts. |
| `SetMoney` | `src: integer`, `account: string`, `amount: integer`, `reason?: string` | `boolean, integer|string` | Sets an account balance. |
| `ChangeMoneyWith` | `src: integer`, `account: string`, `delta: integer`, `reason: string`, `steps: table` | `table` | Changes an account and writes asx_inventory/asx_stashes statements in the same transaction (asx-* only). |
| `MoveMoney` | `src: integer`, `from: string`, `to: string`, `amount: integer`, `reason?: string` | `table` | Moves money between two of a player's accounts in one transaction (asx-* only). |
| `GetSocietyMoney` | `society: string` | `integer?` | A company account's balance. |
| `SocietyDeposit` | `src: integer`, `society: string`, `account: string`, `amount: integer`, `reason?: string`, `steps?: table` | `table` | Player pays a company in one transaction (asx-* only). |
| `SocietyWithdraw` | `src: integer`, `society: string`, `account: string`, `amount: integer`, `reason?: string`, `steps?: table` | `table` | Company pays a player in one transaction (asx-* only). |
| `AddSocietyMoney` | `society: string`, `amount: integer`, `reason?: string` | `table` | Adds company money (asx-* only). |
| `RemoveSocietyMoney` | `society: string`, `amount: integer`, `reason?: string` | `table` | Takes company money (asx-* only). |
| `TransferMoney` | `fromSrc: integer`, `toCitizenId: string`, `account: string`, `amount: integer`, `reason?: string` | `boolean, integer|string` | Moves money to any character, online or offline, atomically. |
| `SetJob` | `src: integer`, `job: string`, `grade: integer` | `boolean, string?` | Sets job and grade (off duty). |
| `SetJobByCitizenId` | `citizenid: string`, `name: string`, `grade: integer` | `table` | Sets the job of a loaded or offline character (asx-* only). |
| `GetLedger` | `accountId: string`, `limit?: integer`, `beforeId?: integer` | `table[]` | Bank history of a character or company, newest first. |
| `SetDuty` | `src: integer`, `onDuty: boolean` | `boolean, string?` | Clocks in or out. |
| `GetJobs` | none | `table` | Every job with its grades. |
| `GetGroup` | `src: integer` | `string?` | user, mod, admin or superadmin. |
| `HasGroup` | `src: integer`, `group: string` | `boolean` | True when the player's group ranks at or above group. |
| `IsAllowed` | `src: integer`, `perm: string` | `boolean` | Platform permission check. |
| `GetMetadata` | `src: integer`, `key?: string` | `any` | One metadata value, or all of them. |
| `SetMetadata` | `src: integer`, `key: string`, `value: any` | `boolean, string?` | Stores a metadata value (saved on the next flush). |
| `RegisterUsableItem` | `item: string` | `boolean` | Routes uses of the item to the calling resource. |
| `IsItemUsable` | `item: string` | `boolean` | True when a resource registered the item. |
| `UseItem` | `src: integer`, `item: string`, `slotData?: table` | `boolean` | Sends a use of the item to the resource that registered it. |
| `ListCharacters` | `src: integer` | `table?` | Character cards of the player's identity: { maxSlots, characters }. |
| `CreateCharacter` | `src: integer`, `data: table` | `boolean, string` | Creates a character in a free slot; returns its citizenid. |
| `DeleteCharacter` | `src: integer`, `citizenid: string` | `boolean, string?` | Deletes one of the player's characters that is not loaded. |
| `LoadCharacter` | `src: integer`, `citizenid: string`, `spawn?: table` | `boolean, table|string` | Selects a character and places the player. |
| `UnloadCharacter` | `src: integer`, `reason?: string` | `boolean, string?` | Saves and unloads the player's character. |
| `SavePlayer` | `src: integer` | `boolean, string?` | Writes the player's character to the database now. |
| `SavePlayers` | none | `boolean, integer` | Writes every loaded character now; the count saved. |
| `SetSkin` | `src: integer`, `skin: table` | `boolean, string?` | Saves and applies the character's appearance. |

| Client export | Parameters | Returns | What it does |
|---|---|---|---|
| `GetPlayerData` | none | `table?` | The local character as last sent by the server. |
| `IsPlayerLoaded` | none | `boolean` | True while a character is loaded. |

## asx-compat-esx

es_extended API surface (getSharedObject, xPlayer, callbacks, commands, usable items, events) mapped onto asx-core, for community scripts written against it.

Depends on: `asx-core`, `americasm-lib`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `Call` | `name: string`, `...: any` | `any` | Forwards one ESX-surface call to asx-core on behalf of the importing resource. |
| `Inv` | `name: string`, `...: any` | `any` | Forwards one ESX-surface item call to asx-inventory on behalf of the importing resource. |
| `SelfTest` | `src: integer` | `table` | Exercises the ESX object for a loaded player: { ok, checks, failures }. |
| `ParityTest` | `src: integer`, `mode: string` | `table` | Exercises extended ESX parity and edge cases for a player: { ok, checks, failures }. |

What maps where:

| ESX | ASX |
|---|---|
| `money`, `bank`, `black_money` accounts | asx-core `cash`, `bank`, `black_money` |
| `getAccounts(minimal?)`, `getAccount`, `getMoney`, `addMoney`, `removeMoney`, `setMoney`, `addAccountMoney`, `removeAccountMoney`, `setAccountMoney` | asx-core account exports (`minimal = true` returns `{ money, bank, black_money }`) |
| `getJob`, `setJob`, `getGroup`, `getIdentifier`, `getPlayTime` | asx-core player data, `SetJob`, `GetGroup` |
| `getMeta(key, subIndex?)`, `setMeta(key, value, subValue?)`, `clearMeta(key, subValues?)` | asx-core `GetMetadata`, `SetMetadata` (with nested table subkey helpers) |
| `get(k)`, `set(k, v)` | per-instance `xPlayer.variables` (pre-populated with `firstName`, `lastName`, `dateofbirth`, `sex`, `height`) |
| `getInventory`, `getInventoryItem`, `addInventoryItem`, `removeInventoryItem`, `setInventoryItem`, `canCarryItem`, `canSwapItem`, `hasItem`, `getWeight`, `getMaxWeight` | the character's pockets in asx-inventory |
| `addWeapon(name, ammo)`, `removeWeapon`, `hasWeapon`, `getWeapon`, `getLoadout(minimal?)` | weapons are items: `WEAPON_PISTOL` is the item `weapon_pistol`; `ammo` adds that many of the weapon's ammo item |
| `addWeaponAmmo`, `removeWeaponAmmo`, `setWeaponAmmo` | add, take, or set the weapon's ammo item count |
| `getCoords(asVector?)`, `updateCoords()`, `setCoords({x, y, z, heading})` | `GetPlayerCoords` / `SetPlayerCoords`; false for invalid or off-map coords |
| `setName(name)`, `getName()` | the display name of that xPlayer only, as in es_extended; the character's name is unchanged |
| `triggerEvent`, `showNotification`, `showHelpNotification`, `showAdvancedNotification` | `TriggerClientEvent` / `cta:lib:notify` |
| `kick(reason)` | `DropPlayer` |
| `ESX.GetPlayerFromId`, `ESX.GetPlayerFromIdentifier`, `ESX.GetExtendedPlayers`, `ESX.GetPlayers`, `ESX.GetNumPlayers`, `ESX.GetIdentifier` | asx-core player lookup exports |
| `ESX.GetJobs`, `ESX.DoesJobExist` | asx-core `GetJobs` |
| `ESX.GetItemLabel(item)` | the item's label in asx-inventory, or nil |
| `ESX.GetWeaponList(byHash?)`, `ESX.GetWeapon(name)`, `ESX.GetWeaponLabel(name)`, `ESX.GetWeaponFromHash(hash)` | weapon items in asx-inventory |
| `ESX.RegisterUsableItem`, `ESX.UseItem(src, item, ...)` | asx-core `RegisterUsableItem`, `UseItem` |
| `ESX.RegisterServerCallback`, `ESX.RegisterCommand`, `ESX.Trace` | `ASX.RegisterServerCallback`, `ASX.RegisterCommand`, `print` |
| `ESX.SavePlayer(xPlayer, cb?)`, `ESX.SavePlayers(cb?)` | asx-core `SavePlayer`, `SavePlayers` |
| `ESX.SetTimeout(msec, cb)`, `ESX.ClearTimeout(id)` | `CreateThread` + `Wait` with cancellation handle |
| `ESX.Math.*` (`Round`, `GroupDigits`, `Trim`), `ESX.Table.*` (`SizeOf`, `Set`, `IndexOf`, `LastIndexOf`, `Find`, `FindIndex`, `Filter`, `Map`, `Reverse`, `Clone`, `Concat`, `Join`, `Sort`), `ESX.GetRandomString`, `ESX.DumpTable` | pure Lua helpers in `shared/esx.lua` |
| `ESX.CreatePickup` | not supported (ASX uses ground drop containers in asx-inventory) |
| `ESX.OneSync.*` (`SpawnVehicle`, `SpawnObject`, `SpawnPed`, `SpawnPedInVehicle`, `GetPlayersInArea`, `GetClosestPlayer`, `GetVehiclesInArea`, `GetClosestVehicle`, `GetObjectsInArea`, `GetClosestObject`, `GetPedsInArea`, `GetClosestPed`) | not supported (use platform server natives and asx-vehicles) |
| `ESX.RefreshJobs` | not supported (jobs are defined in `asx-core/shared/config.lua` and seeded on startup) |
| `ESX.RegisterPlayerMethodOverrides` | not supported (`xPlayer` wrappers are built per importing resource) |
| `ESX.DiscordLog`, `ESX.DiscordLogFields` | not supported (no webhook logging in ASX) |
| `ESX.GetConfig` | not supported (use `ASXConfig` from `@asx-core/shared/config.lua`) |
| `ESX.GetWeaponComponent` | not supported (ASX weapons do not have attachment components) |
| `xPlayer.setGroup` | not supported (groups come from `americasm-permissions` ACEs) |
| `xPlayer.setMaxWeight` | not supported (pocket weight limits are fixed in `asx_stashes`) |
| `xPlayer.addWeaponComponent`, `xPlayer.removeWeaponComponent`, `xPlayer.hasWeaponComponent` | not supported (ASX weapons do not have attachment components) |
| `xPlayer.setWeaponTint`, `xPlayer.getWeaponTint` | not supported (ASX weapons do not have tint indices) |
| `xPlayer.syncInventory` | not supported (asx-inventory owns and syncs inventory automatically) |
| `xPlayer.executeCommand` | not supported (no server native to run arbitrary client commands) |

Each server tick allows a limited number of database calls. A script that changes many items in one go (more than about ten item calls without a `Wait`) gets "could not save the change" from the later ones; split the work with `Wait(0)`.

## asx-multichar

ASX character selection: slot cards, play, delete with typed confirmation, and /logout back to selection in a private routing bucket.

Depends on: `asx-core`, `americasm-lib`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `IsSelecting` | `src: integer` | `boolean` | True while the player is on the character selection screen. |
| `CharacterCount` | `src: integer` | `integer?` | Characters listed on the player's selection screen, nil when not selecting. |
| `EndSelection` | `src: integer` | `boolean` | Ends selection state (asx-identity calls it once a new character spawned). |

## asx-identity

ASX new-character registration (name, date of birth, sex, height) and first-arrival picker.

Depends on: `asx-core`, `asx-multichar`, `americasm-lib`.

## asx-inventory

ASX slot and weight inventory: pockets, hotbar, stashes, trunks, gloveboxes and ground drops. Every change is one database transaction under container locks.

Depends on: `americasm-mysql`, `asx-core`, `americasm-lib`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `GetItems` | none | `table` | Item definitions. |
| `GetInventory` | `invId: string` | `table?` | A container's slots, weight and limits. |
| `GetItemCount` | `invId: string`, `item: string` | `integer` | How many of an item a container holds. |
| `CanCarry` | `invId: string`, `item: string`, `count: integer` | `boolean` | True if the items fit by slots and weight. |
| `AddItem` | `invId: string`, `item: string`, `count: integer`, `metadata?: table` | `table` | Result { ok, error }. asx-* and trusted resources only. |
| `RemoveItem` | `invId: string`, `item: string`, `count: integer` | `table` | Result { ok, error }. asx-* and trusted resources only. |
| `BuyItem` | `src: integer`, `item: string`, `count: integer`, `price: integer`, `account: string`, `reason: string` | `table` | Charges the player and adds the items to their pockets in one transaction. |
| `SellItem` | `src: integer`, `item: string`, `count: integer`, `price: integer`, `account: string`, `reason: string` | `table` | Takes the items from the player's pockets and pays them in one transaction. |
| `RegisterContainer` | `invId: string`, `kind: string`, `label: string`, `slots: integer`, `weight: integer`, `owner?: string` | `table` | Creates a stash, trunk, glovebox, society or property container if it does not exist. |
| `OpenContainer` | `src: integer`, `invId: string`, `at?: table` | `table` | Lets the player see and move items in the container until they close it. With `at = { x, y, z, reach }` it also closes once they walk away from that spot. |
| `ArmedWeapons` | `playerId: integer` | `integer[]` | Game weapon hashes the player holds because the item is in their pockets. |
| `OpenPockets` | `src: integer`, `target: integer`, `reach?: number` | `table` | Opens a nearby player's pockets to `src` (a search). Closes when they move apart. The caller decides whether the search is allowed. |
| `PlayerInventoryId` | `src: integer` | `string?` | The loaded character's pockets id. |
| `GetPlaced` | `citizenid?: string` | `table` | Props set down from the pockets (all, or one character's): id, owner, item, position, heading, bucket and prop. |

Food and drink (bread, sandwich, water, coffee, and the restaurant burger, hot dog, pizza slice, donut, ice cream and soda) are usable from the hotbar; each use takes one. Food with a `shelfLife` gets `metadata.expires` (unix seconds) when it is made, and the screen shows how long it keeps. Once it has gone off, using it throws it away instead. Stacks of the same food keep the soonest expiry.

Props: an item with `place` (camping chair, floor lamp, tent, potted plant) is set down in front of the player when used. Its owner picks it up again with `G` next to it. A character may have 10 out and the server 500 (`ASXInventoryConfig.place`). They are kept in `asx_placed` and stand again after a restart. Car trunks are containers named `trunk:<plate>` with 20 slots and 50 kg, set in `ASXInventoryConfig.trunk`. Gloveboxes are `glovebox:<plate>` with 5 slots and 10 kg (`ASXInventoryConfig.glovebox`) and open only from a seat in that car.

Weapons: an item with a `weapon` hash (the pistol and the flashlight in the default list) puts that game weapon in the player's weapon wheel while the item is in their pockets, and takes it away when the item leaves them (dropped, stored, searched off them, sold). Each weapon item gets a serial in its metadata when it is made. `ArmedWeapons(playerId)` lists the hashes a player holds this way.

Ground drops: with nothing else open, the inventory shows the ground at your feet. Putting an item there makes a drop (a box on the ground) that everyone within 2 m shares. A drop is removed once it is empty, or with its items 15 minutes after its last change (`dropLifetimeSeconds`). At most 200 drops exist at once (`maxDrops`). Drops do not survive a server restart.

| Client export | Parameters | Returns | What it does |
|---|---|---|---|
| `IsOpen` | none | `boolean` | True while the inventory screen is open. |

## asx-shops

ASX stores: markets, hardware and licensed gun stores. Prices and distance are checked on the server; money and items change in one transaction.

Depends on: `americasm-lib`, `asx-core`, `asx-inventory`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `GetShops` | none | `table` | Shop locations and their catalogs. |

## asx-banking

ASX banks and ATMs: balances, deposits, withdrawals, transfers, paged history and company accounts for bosses.

Depends on: `americasm-lib`, `asx-core`.

## asx-billing

ASX bills: players and on-duty workers send bills, the recipient pays or declines. Company bills pay into the company account in the same transaction that marks them paid.

Depends on: `americasm-mysql`, `americasm-lib`, `asx-core`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `SendBill` | `src: integer`, `target: integer`, `amount: integer`, `label: string`, `company?: boolean` | `table` | Bill a nearby player. With company set, the bill is from the sender's job and pays into its company account. Result { ok, value = bill id, error }. asx-* only. |
| `GetBills` | `citizenid: string` | `table` | A character's unpaid and recent bills, newest first: { toPay = {...}, sent = {...} }. |

## asx-society

ASX companies: boss menu with staff, ranks, wages and company storage, and payday from the company account.

Depends on: `americasm-mysql`, `americasm-lib`, `asx-core`, `asx-inventory`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `RunPayday` | none | `boolean` | Starts a payday now (it also runs on its own timer). Workers are paid over the next ticks. asx-* only. |
| `GetWage` | `job: string`, `grade: integer` | `integer` | Current wage of a rank, after any change by the boss. |

## asx-vehicles

ASX owned vehicles: dealership, plates, keys and locks. The server spawns every owned car and checks keys by distance; payment and ownership are one transaction.

Depends on: `americasm-mysql`, `americasm-lib`, `asx-core`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `GetCatalog` | none | `table` | Vehicle models with label, class, seats and price. |
| `GetOwned` | `citizenid: string` | `table` | Vehicles a character owns: plate, model, label, state, garage, impound fee. |
| `HasKey` | `citizenid: string`, `plate: string` | `boolean` | True for the owner and anyone given a key. |
| `CreateOwned` | `citizenid: string`, `model: string`, `garage: string`, `job?: string` | `table` | Adds a vehicle to a character without payment. Result { ok, value = plate, error }. asx-* only. |
| `Spawn` | `src: integer`, `plate: string`, `x: number`, `y: number`, `z: number`, `heading: number` | `table` | Spawns a stored owned vehicle and marks it out. Result { ok, value = net id, error }. asx-* only. |
| `Despawn` | `plate: string`, `state: string`, `garage?: string`, `fee?: integer` | `table` | Removes a spawned vehicle and sets it stored or impounded. Result { ok, error }. asx-* only. |
| `GetSpawned` | `plate: string` | `table?` | Net id and position of a spawned owned vehicle. |
| `NearestSpawned` | `src: integer`, `radius: number` | `table?` | The closest spawned owned vehicle to a player within the radius: plate, net id, owner, distance. |

## asx-garages

ASX garages and impound: park and take out owned vehicles at surveyed spots, police impound, pay to release.

Depends on: `americasm-mysql`, `americasm-lib`, `asx-core`, `asx-vehicles`.

## asx-housing

ASX homes: buy and sell apartments, private storage and shared keys. Payment and ownership change in one transaction.

Depends on: `americasm-mysql`, `americasm-lib`, `asx-core`, `asx-inventory`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `GetHomes` | `citizenid: string` | `table` | Homes a character owns or holds a key for. |
| `HasAccess` | `citizenid: string`, `home: string` | `boolean` | True for the owner and key holders. |
| `InsideHome` | `src: integer` | `string?` | The home the player is inside, or nil. Inside, the player is in the home's own routing bucket. |

## asx-jobs

ASX jobs: on-duty permissions (EMS may /revive), paid route jobs (deliveries, trucking and taxi fares), and a server-authoritative taxi meter. Routes are set in `ASXJobsConfig.routes`: each has a command, its stops, a flat pay per stop plus optional pay per metre from the last stop, and optionally a job that must be on duty and whether the player must arrive in a vehicle. One shift at a time.

The taxi meter (`ASXJobsConfig.taxiMeter`) computes fare on the server from the taxi job's rates (`routes.taxi.pay` base fare, `routes.taxi.perMetre` per metre, plus `taxiMeter.perSecond` while running; paused time and movement are not charged). The HUD meter is shown to both the driver and passengers in the same vehicle; only the driver can start, pause, resume, reset or stop it. Stopping with a passenger sends them a bill through `asx-billing` (`F7`).

Depends on: `americasm-lib`, `asx-core`, `asx-billing`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `Can` | `src: integer`, `permission: string` | `boolean` | True when the player holds a permission, duty permissions included. |
| `GetRoute` | `src: integer` | `table?` | The player's current route shift of any kind: kind, next stop, what it pays, stops done, earned. |
| `GetDelivery` | `src: integer` | `table?` | Same, only during a delivery shift. |
| `CalculateTaxiFare` | `distance: number`, `elapsed: number` | `integer` | Server taxi fare from distance (metres) and running time (seconds) using the taxi job's rates. |
| `GetTaxiMeter` | `src: integer` | `table?` | Active taxi meter snapshot for a driver (`isDriver = true`) or attached passenger (`isDriver = false`), or nil. |

## asx-police

Police on duty: cuffs, escort, search, fines, jail, dispatch calls and the MDT. Every action works on the nearest player within 2.5 m; the server picks them, not the client.

Depends on: `americasm-mysql`, `americasm-lib`, `asx-core`, `asx-inventory`, `asx-billing`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `Alert` | `kind: string`, `x: number`, `y: number`, `z: number`, `text: string` | `integer` | Sends a dispatch call with a map pin to every on-duty officer (for example a shop robbery). Returns how many officers got it. |
| `IsCuffed` | `src: integer` | `boolean` | True while the player is in cuffs. |
| `JailedUntil` | `src: integer` | `integer` | Unix time the jail time ends, or 0. |

Rules:
- Search needs the person cuffed or downed. Escort and jail need cuffs.
- Fines are company bills from the police (up to $25,000) and are paid in the bills screen.
- Jail time (1 to 60 minutes) is stored on the character, so leaving and coming back does not end it. Jailed players who leave the cell are put back.
- The cell and the release point are in `ASXPoliceConfig.jail` and `.release`. The defaults are verified spots near Harbor Plaza, not a real station.
- The MDT searches people by name or citizen ID, checks plates, and keeps warrants and reports (tables `asx_warrants` and `asx_police_reports`).
- Seating a cuffed person in a car is not possible yet: the platform has no native to put a player in a vehicle seat.

## asx-ems

EMS on top of the platform's downed state. americasm-death-respawn downs players, sends distress calls to medics, handles `/revive` and hospital respawn; asx-ems adds treatment with bills and the hospital check-in.

Depends on: `americasm-lib`, `asx-core`, `asx-billing`, `asx-jobs`, `americasm-death-respawn`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `MedicsOnDuty` | none | `integer` | How many medics are on duty right now. |

Rules:
- `/treat` works on the nearest patient within 3 m, downed patients first. A downed patient is revived through the platform's `RevivePlayer` (which checks the medic's permission, distance and world); an injured one is healed to full.
- Each treatment bills the patient into the EMS company account: $500 for a revive, $150 for first aid. A failed bill does not undo the treatment.
- The check-in desk at Harbor Medical heals for $1,000 from the bank, paid into the EMS account. It is open only while no medic is on duty, and never charges when the player's health is unknown.

## asx-gathering

Fishing and mining. At a spot with the tool (a fishing rod or a pickaxe from the hardware store), `E` starts a try; after the activity's seconds, if the player stayed at the spot, they get one random yield. The buyer at the same spot buys the haul into the bank. Activities, tools, odds, prices and spots are in `ASXGatheringConfig`.

Depends on: `americasm-lib`, `asx-core`, `asx-inventory`. No exports.

## asx-mechanic

Repairs, cleaning and inspection of the nearest spawned car, for mechanics on duty, and a repair kit anyone can use. Needs the engine's vehicle health and dirt natives (engine task T-018); until a server has them every action answers "not available on this server yet" and a used repair kit goes back to the pockets.

Depends on: `americasm-lib`, `asx-core`, `asx-inventory`, `asx-vehicles`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `Available` | none | `table` | Which actions this server can do: `{ inspect, repair, clean, kit }`. |

## Engine natives and test stand-ins

`ASX.native(name)` (server, from `@asx-core/imports.lua`) returns an engine native, or nil while the server build lacks it. Use it for natives that are still arriving (`SetPedIntoVehicle`, `TaskLeaveVehicle`, vehicle health and dirt) and answer "not available" when it is nil.

`ASX.onShot(fn)` calls `fn(shot)` for every shot report from the engine (engine task T-016), with `shot = { src, weapon, x, y, z, hit, victim, count }`. The event name is `ASX.SHOT_EVENT`. Only the server can raise it; players cannot.

Headless tests can stand in for natives. Each ASX resource has these exports, which only answer calls that come from no resource (the test harness):

| Export | What it does |
|---|---|
| `AsxEngineStub(name, mode, ret)` | `"stub"`: the native records each call and returns `ret`. `"absent"`: as if the engine lacked it. Anything else: back to the real native. |
| `AsxEngineCalls()` | The calls stubs recorded since the last read. |
| `AsxEngineEmit(name, ...)` | Raises a server event as the engine would, for example a shot report. |

## asx-integration

Development checks across ASX resources. Not needed on a live server.

Depends on: `americasm-lib`, `asx-core`, `asx-compat-esx`, `asx-inventory`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `EsxItems` | `src: integer` | `table` | Runs the ESX item methods for a loaded player and returns what each gave. |


## From C#

A C# server resource ([CSHARP.md](CSHARP.md)) uses ASX the same way Lua does: exports and server events. Two things differ from an `asx-*` Lua resource:

1. **Trust.** asx-core and asx-inventory only take changes from `asx-*` resources and those listed in `trustedResources` in `resources/asx-core/shared/config.lua`. Add the C# resource's name there, for example `trustedResources = { "payday" }`. Otherwise every change returns `caller not allowed`.
2. **No import.** `@asx-core/imports.lua` is Lua, so there is no `ASX` object, `lib.callback` or ESX surface in C#. Call the exports directly:
   - Reads return the value itself: `GetMoney` gives a number, `GetPlayerData` a table, `PlayerInventoryId` a string, nil as `null`.
   - Changes return `{ ok, value, error }`: in asx-core, the exports marked with `boolean, string?` above, and every change in asx-inventory (`AddItem`, `RemoveItem`, `RegisterContainer`, `OpenContainer`, `BuyItem`, `SellItem`). Read them as `Dictionary<string, object>`.
   - Server events (below) arrive with the same arguments; a Lua table arrives as `Dictionary<string, object>`.

```csharp
using AmericasM;

public class Payday : BaseScript
{
    public Payday()
    {
        // A character was loaded: data is the same table Lua handlers get.
        EventHandlers["asx:playerLoaded"] += new Action<int, Dictionary<string, object>>((src, data) =>
            Debug.WriteLine($"{data["firstname"]} {data["lastname"]} joined as player {src}"));

        // Reads return the value itself (nil -> null).
        RegisterCommand("balance", (player, args, raw) =>
        {
            var bank = Exports["asx-core"].Call<long?>("GetMoney", player, "bank");
            Debug.WriteLine($"player {player} has {bank} in the bank");
        });

        // Changes return { ok, value, error }.
        RegisterCommand("payday", (player, args, raw) =>
        {
            var r = Exports["asx-core"].Call<Dictionary<string, object>>("AddMoney", player, "bank", 250, "payday");
            if (r is null || !(r.TryGetValue("ok", out var ok) && ok is true))
                Debug.WriteLine($"payday failed: {(r != null && r.TryGetValue("error", out var e) ? e : "no answer")}");
        });

        // Items go through asx-inventory; the pockets of a player are a container id.
        RegisterCommand("bread", (player, args, raw) =>
        {
            var pockets = Exports["asx-inventory"].Call<string>("PlayerInventoryId", player);
            var r = Exports["asx-inventory"].Call<Dictionary<string, object>>("AddItem", pockets, "bread", 1);
            Debug.WriteLine($"bread: {(r != null && r["ok"] is true ? "given" : "refused")}");
        });
    }
}
```

Each call to a change export uses database calls, and a server tick allows only so many. Spread long runs of changes over ticks with `await Delay(0)`.

What has been checked: this example compiles against `AmericasM.Runtime`. The ASX test tool runs Lua only, so no C# resource has yet run against ASX in a test or in game.

## Server events

Listen with `AddEventHandler` on the server.

| Event | Arguments | When |
|---|---|---|
| `asx:ready` | none | asx-core finished migrations and seeding. |
| `asx:playerLoaded` | `src, player` | A character was loaded. `player` is the same table as `GetPlayerData`. |
| `asx:playerLogout` | `src, citizenid, reason` | A character was unloaded (logout, switch, disconnect). |
| `asx:setJob` | `src, job, previousJob` | Job, rank or duty changed. |
| `asx:accountChanged` | `src, account, balance` | A balance changed. |
| `asx:societyChanged` | `society, balance` | A company balance changed. |

## Client events

| Event | Arguments | When |
|---|---|---|
| `asx:playerLoaded` | `player` | Your character was loaded. |
| `asx:playerLogout` | `citizenid, reason` | Your character was unloaded. Close your screens. |
| `asx:setJob` | `job` | Your job, rank or duty changed. |
| `asx:setAccountMoney` | `{ account, money }` | One of your balances changed. |
| `asx:setMetadata` | `key, value` | Your character metadata changed. |
| `asx:inventory:update` | `snapshot` | Your pockets or the open container changed. |
| `asx:billing:received` | `{ id, label, amount, from }` | You were sent a bill. |

## Keys and commands

| Key or command | Resource | Who | What it does |
|---|---|---|---|
| `I` | asx-inventory | everyone | Inventory, with the ground at your feet on the other side. `1`–`5` use the hotbar. |
| `K` | asx-inventory | everyone | Open the trunk of the car next to you; it must be unlocked, and locking it or walking away shuts it. From a seat, opens the glovebox instead. |
| `F7` | asx-billing | everyone | Bills: pay, decline, send. |
| `F6` | asx-society | company bosses | Boss menu: staff, wages, money, storage. |
| `L` | asx-vehicles | key holders | Lock or unlock the closest vehicle you hold a key for. |
| `E` at a point | several | everyone | Shops, banks, ATMs, dealership, garages, impound, apartments. |
| `/duty` | asx-core | workers | Clock in or out. EMS on duty may use `/revive`. |
| `/deliveries` | asx-jobs | everyone | Start or end a delivery shift. |
| `E` at the Police Armory (Roadworks) | asx-shops | police on duty | Gear charged to the police company account. |
| `E` at a company stash point | asx-society | staff on duty | Company storage: police locker at Roadworks, EMS supply room at Harbor Medical. |
| `/seat`, `/unseat` | asx-police | police on duty | Put the cuffed person in the nearest car, or take them out (waits on engine task T-017). |
| `/repair`, `/clean`, `/inspect` | asx-mechanic | mechanics on duty | Work on the nearest car (waits on engine task T-018). |
| `/leave` | asx-housing | inside a home | Go back outside. |
| `/outfits`, `/outfit save\|wear\|delete <name>` | asx-housing | inside a home | The wardrobe: up to 10 outfits per character. |
| `/trucking` | asx-jobs | everyone | Start or end a trucking shift. Stops pay only when you arrive in a vehicle; longer legs pay more. |
| `/fares` | asx-jobs | taxi on duty | Start or end taxi fares: drive to each pickup and drop-off; pay grows with the distance. |
| `F5` or `/taximeter` (`/meter`) | asx-jobs | taxi on duty | Toggle taxi meter cursor controls (`Esc` or `F5` returns to driving). Passengers in the same vehicle see the live meter read-only. |
| `/taximeter start\|pause\|resume\|reset\|stop` | asx-jobs | taxi on duty | Control the taxi meter directly from chat (also `/meter ...`). Stopping with a passenger bills them via `asx-billing`. |
| `/impound` | asx-garages | police on duty | Send the closest vehicle to the impound lot. |
| `/revive <id>` | americasm-death-respawn | EMS on duty | Revive a downed player next to you. |
| `F9` or `/mdt` | asx-police | police on duty | MDT: people, plates, warrants, reports. |
| `/cuff`, `/escort`, `/search` | asx-police | police on duty | Act on the nearest person. `/cuff` again takes the cuffs off. |
| `/fine <amount> <reason>`, `/jail <minutes>` | asx-police | police on duty | Fine or jail the nearest person. |
| `/backup` | asx-police | police on duty | Call every officer on duty to your position. |
| `/911 <what happened>` | asx-police | everyone | Call the police to your position. Once every 30 seconds. |
| `/treat` | asx-ems | medics on duty | Revive or heal the nearest patient and bill them. |
| `E` at Harbor Medical | asx-ems | everyone | Hospital check-in while no medic is on duty. |

Keys can be changed by each player in the game's key bindings.
