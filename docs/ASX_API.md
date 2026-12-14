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
| `OpenContainer` | `src: integer`, `invId: string` | `table` | Lets the player see and move items in the container until they close it. |
| `PlayerInventoryId` | `src: integer` | `string?` | The loaded character's pockets id. |

Food and drink (bread, sandwich, water, coffee) are usable from the hotbar; each use takes one. Car trunks are containers named `trunk:<plate>` with 20 slots and 50 kg, set in `ASXInventoryConfig.trunk`.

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

## asx-jobs

ASX jobs: on-duty permissions (EMS may /revive) and a paid delivery route.

Depends on: `americasm-lib`, `asx-core`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `Can` | `src: integer`, `permission: string` | `boolean` | True when the player holds a permission, duty permissions included. |
| `GetDelivery` | `src: integer` | `table?` | The player's current delivery shift: next stop, drops done, earned. |

## asx-integration

Development checks across ASX resources. Not needed on a live server.

Depends on: `americasm-lib`, `asx-core`, `asx-compat-esx`, `asx-inventory`.

| Server export | Parameters | Returns | What it does |
|---|---|---|---|
| `EsxItems` | `src: integer` | `table` | Runs the ESX item methods for a loaded player and returns what each gave. |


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
| `I` | asx-inventory | everyone | Inventory. `1`–`5` use the hotbar. |
| `K` | asx-inventory | everyone | Open the trunk of the car next to you. It must be unlocked; locking it or walking away shuts it. |
| `F7` | asx-billing | everyone | Bills: pay, decline, send. |
| `F6` | asx-society | company bosses | Boss menu: staff, wages, money, storage. |
| `L` | asx-vehicles | key holders | Lock or unlock the closest vehicle you hold a key for. |
| `E` at a point | several | everyone | Shops, banks, ATMs, dealership, garages, impound, apartments. |
| `/duty` | asx-core | workers | Clock in or out. EMS on duty may use `/revive`. |
| `/deliveries` | asx-jobs | everyone | Start or end a delivery shift. |
| `/impound` | asx-garages | police on duty | Send the closest vehicle to the impound lot. |
| `/revive <id>` | americasm-death-respawn | EMS on duty | Revive a downed player next to you. |

Keys can be changed by each player in the game's key bindings.
