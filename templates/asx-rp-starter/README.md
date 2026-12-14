# ASX roleplay starter

A ready-made `server.toml` for a roleplay server on ASX: characters, inventory, shops, banking,
bills, company boss menus, car dealership, garages and impound, apartments, duty pay and a delivery
job, all on the Harbor area of the map.

## Use it

1. Copy `server.toml` next to `americasm-server.exe`, with the release's `resources` folder beside it.
2. Change `[server] name`, and add your own identity to `[admin] admin_identities`.
3. Run `.\americasm-server.exe --config server.toml`.

The full walk-through, including your first script, is in `docs/ASX_QUICKSTART.md`.

## What it changes from the default server

| Setting | Value | Why |
|---|---|---|
| `enable_economy` | `false` | ASX keeps all money in its own tables. |
| `enable_police` | `false` | Police are players with the police job. |
| `allow_ace_mutate_resources` | adds `asx-jobs` | So EMS on duty may use `/revive`. |
| Ports | 30210–30213, 40210 | Game, remote console, downloads, admin API, web panel. |

## Remove a feature

Delete its name from `enabled_resources`. Resources that depend on it will refuse to start and say
which one they need, so remove those too:

| Resource | Needs |
|---|---|
| `asx-garages` | `asx-vehicles` |
| `asx-shops`, `asx-housing`, `asx-society` | `asx-inventory` |
| everything `asx-*` | `asx-core` |
