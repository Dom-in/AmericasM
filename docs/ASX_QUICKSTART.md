# ASX quickstart

ASX is the roleplay framework that ships with AmericasM. This page gets a roleplay server running in
about ten minutes and shows how to write your first script on top of it.

## 1. Start a roleplay server

1. Copy `templates/asx-rp-starter/server.toml` next to `americasm-server.exe`.
2. Make sure the `resources` folder from the release sits beside it.
3. Start the server:

   ```powershell
   .\americasm-server.exe --config server.toml
   ```

   To validate a config without starting the server: `.\americasm-server.exe --check-config --config server.toml` (prints `config OK`; non-zero exit on error).

4. Wait for `[asx-core] schema ready` in the console. The tables are created on the first start; there
   is nothing to import.
5. Join with the AmericasM launcher on `127.0.0.1:30210` (or your server's address).

The starter uses ports 30210 (game), 30212 (downloads), 30211 (remote console, local only),
30213 (admin API, local only) and 40210 (web panel, local only). Open only 30210 and 30212 in your
firewall.

## 2. Make yourself staff

Staff commands need the platform `admin` group. Add your player identity (it starts with `cta:` and
is shown in the server console when you join) to `[admin] admin_identities` in `server.toml`, then
restart.

Useful staff commands in chat:

| Command | What it does |
|---|---|
| `/setjob <id> police 4` | Make a player Police Chief. Grades start at 0. |
| `/setjob <id> ambulance 3` | Make a player Chief of Medicine. |
| `/givemoney <id> bank 5000` | Give money. `cash`, `bank` or `black_money`. |
| `/removemoney <id> cash 100` | Take money. |

After that, bosses hire, promote and pay their own staff in the boss menu (F6).

## 3. What players get

| Where | What |
|---|---|
| First join | Character slots showing playtime and where each character was last seen, then a short identity form. `/logout` goes back. |
| `I` | Inventory with a 5-slot hotbar (`1`–`5`). |
| Shops on the map | Downtown 24/7 Market, Westside Sporting Goods, Alpha Gas Station, Harbor Pharmacy, Harbor Electronics. The hardware store sells fishing rods and pickaxes. |
| Bank and ATMs | Harbor Central Bank, Alpha Gas Station ATM, Harbor Medical ATM. |
| `F7` | Bills: pay, decline, send. Police, EMS and mechanics bill on behalf of their company. |
| `F6` | Boss menu for company bosses: staff, wages, company money, storage. |
| Harbor Motors | Car dealership at the Harbor Roadside Lot. `L` locks your car. |
| Garages | Truck Route and Back Alley Loading Bay. Impound lot at the Roadworks Checkpoint. |
| Harbor Plaza Apartments | Buy a home with private storage and give keys to friends. "Go inside" puts you in a private copy of the world; there `/outfits` and `/outfit save\|wear\|delete <name>` keep up to 10 outfits. `/leave` goes out. |
| Ground and glovebox | Drag items to the ground to drop them, for anyone nearby to pick up. `K` in a car opens its glovebox. |
| Police | `/cuff`, `/escort`, `/seat`, `/unseat`, `/search`, `/fine`, `/jail`. The armory and locker are at the police station. |
| EMS | `/treat` revives or heals the nearest patient. The Harbor Medical desk checks patients in when no medic is on duty. |
| Mechanics | `/inspect`, `/repair` (uses a repair kit), `/clean`. |
| `/duty` | Clock in or out. On-duty staff are paid every 15 minutes from the company account. |
| `/deliveries`, `/trucking`, `/fares` | Paid routes: deliveries between the stores, longer truck runs, taxi fares (taxi job). |
| `F5` or `/taximeter` (`/meter`) | Taxi meter for on-duty taxi drivers (`start`, `pause`, `resume`, `reset`, `stop`). Shown to seated passengers and billed via `F7` on stop. |
| Fishing spot, quarry | `E` with a rod or pickaxe gives fish or ore; the buyer at the spot pays into the bank. |

Every price, place and limit is in the `shared/config.lua` of the resource it belongs to.

### Custom item icons

Every item in `resources/asx-inventory/shared/items.lua` declares its canonical
`icon = "<file>.svg"` under `resources/asx-inventory/ui/icons/` (the single item-to-icon mapping,
sent from Lua to the inventory and shop screens). Icons are rendered as CSS masks tinted with
`currentColor` (`var(--text)` at rest, `var(--brand-hi)` on hover or selection), so they inherit
the shared server theme automatically. Unknown items fall back to `package.svg`, and ASX screens
only load icons listed in `[nui] files` (zero failing fetches for unlisted files).

Server-owner icon overrides will use the single shared server-served override folder from `T-026`
(`item_icons_dir`, served by the platform asset server and shared with `americasm-inventory`) once
`T-026` merges. Any custom monochrome SVG should use a `24x24` `viewBox`, `fill="none"`,
`stroke="currentColor"`, `stroke-width="1.75"`, and round caps and joins.

## 4. Write your first script

Create `resources/my-parking-tickets/resource.toml`:

```toml
[resource]
api_version = 2
name = "my-parking-tickets"
version = "0.1.0"
dependencies = ["americasm-lib", "asx-core"]

[imports]
shared = ["@americasm-lib/init.lua", "@asx-core/shared/config.lua", "@asx-core/imports.lua"]

[scripts]
server = ["server.lua"]
```

And `resources/my-parking-tickets/server.lua`:

```lua
ASX.RegisterCommand("ticket", "user", function(xPlayer, args, showError)
    local job = xPlayer.getJob()
    if job.name ~= "police" or not job.onduty then
        return showError("only police on duty can write tickets")
    end
    local res = exports["asx-billing"]:SendBill(xPlayer.source, args.player.source, 150, "Parking ticket", true)
    if not res.ok then
        return showError(res.error)
    end
    ASX.Notify(xPlayer.source, "Ticket sent")
end, false, {
    help = "Write a parking ticket",
    arguments = { { name = "player", type = "player", help = "player id" } },
})
```

Two more steps:

1. Add `"my-parking-tickets"` to `enabled_resources` in `server.toml`.
2. Add `"my-parking-tickets"` to `trustedResources` in `resources/asx-core/shared/config.lua`.
   Exports that move money only accept calls from `asx-*` resources and the names listed there.

Restart the server. The ticket arrives in the player's bills (F7) and is paid into the police
company account.

## 5. Test it without the game

```powershell
.\americasm-cli.exe test resources\my-parking-tickets
```

The test runner starts a server and a client in memory with an empty database and runs every
`tests/*.test.lua`. The ASX resources' own tests are good examples to copy from.

## 6. Coming from another framework

`asx-compat-esx` answers `exports["es_extended"]:getSharedObject()` and the usual `xPlayer` calls,
so many existing scripts run with no changes, including weapons as items, `setCoords` and `ESX.SavePlayer`.
New scripts should use `ASX` directly. C# server scripts use ASX through its exports: see "From C#" in
[ASX_API.md](ASX_API.md).

## 7. Theme

Every ASX in-game screen reads the shared AmericasM UI theme through `americasm-lib/ui/theme.js`
using the standard CSS custom properties (`--brand`, `--brand-hi`, `--brand-deep`, `--brand-soft`,
`--radius`, `--radius-sm`, `--font-sans`). One configuration styles both core overlays and all ASX
screens together; see "Your server's look" in [SERVER_ADMIN_GUIDE.md](SERVER_ADMIN_GUIDE.md) for the
full reference.

| ConVar | Format | Default | What it sets |
|---|---|---|---|
| `ui_brand` | `#RRGGBB` | `#5B8E1C` | Primary accent colour (`--brand`, `--brand-hi`, `--brand-deep`, `--brand-soft`). |
| `ui_radius` | `0`–`24` (px at 1080p) | `14` | Panel and control corner radii (`--radius`, `--radius-sm`). |
| `ui_font` | Font family name | `Inter` | Primary UI typeface (`--font-sans`). |
| `ui_hide` | Comma-separated ids | `""` | Built-in UI elements to hide. |

Example `server.cfg` block:

```cfg
# Shared in-game UI theme (core overlays and all ASX screens)
setr ui_brand "#5B8E1C"
setr ui_radius 14
setr ui_font "Inter"
setr ui_hide ""
```

Changing any of these replicated ConVars in the server console (for example `setr ui_brand "#C0392B"`)
updates every open screen live without restarting resources.

## Next

- [ASX_API.md](ASX_API.md): every export, event, key and command.
- [ASX_ARCHITECTURE.md](ASX_ARCHITECTURE.md): how the resources fit together, and the rules they
  follow so money and items can never be duplicated.
