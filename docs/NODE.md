# JavaScript and TypeScript server scripts (Node.js)

A server resource can be written in JavaScript or TypeScript and run by a real Node.js. Scripts get npm packages through `require`, Node's own modules (`fs`, `http`, `crypto`, ...), `async`/`await` and timers, plus the server API below.

Node runs only on the server. Client scripts still use Lua.

## Set up the server

Install Node.js 22.13 or newer on the server machine. The server starts `node` from `PATH` the first time a Node resource starts. To use another Node, set `AMERICASM_NODE` to its path:

```powershell
$env:AMERICASM_NODE = 'C:\Program Files\nodejs\node.exe'
```

All Node resources share one Node process. It stops when the last Node resource stops.

## Write a resource

Set `runtime = "node"` and list the scripts:

```toml
[resource]
name = "shop"
version = "1.0.0"
runtime = "node"

[scripts]
server = ["server/main.ts"]
```

```ts
// server/main.ts
const { randomUUID } = require('node:crypto');

onNet('shop:buy', (item: string) => {
  const player = source;
  const receipt = randomUUID();
  GlobalState.lastSale = { item, receipt };
  emitNet('shop:bought', player, item, receipt);
});

RegisterCommand('restock', (src: number, args: string[]) => {
  console.log(`restock by ${src}: ${args.join(' ')}`);
}, true);

exports('price', (item: string): number => (item === 'bread' ? 5 : 10));
```

Each script runs as a CommonJS module with the resource's folder as its base, so `require('./lib/db')` and packages in the resource's `node_modules` work. Run `npm install` in the resource folder; `node_modules` does not need to be listed in `resource.toml`.

`console.log` and friends go to the server log under the resource's name.

A converted resource whose scripts are all JavaScript or TypeScript gets `runtime = "node"` automatically.

### TypeScript

`.ts` files are compiled when the resource starts:

- If the resource has the `typescript` package (`npm i -D typescript`), its compiler is used, and all of TypeScript works.
- Otherwise Node removes the types. Enums, namespaces and constructor parameter properties need generated code, so they then fail with a message that says to add `typescript`.

Type-check in your editor with [`americasm-node.d.ts`](americasm-node.d.ts): copy it into the resource and add it to `tsconfig.json` (`"files"` or `"include"`).

ES module entry files (`.mjs`, top-level `import`) are not supported: scripts run as CommonJS so each resource gets its own globals. Use `require`, or build the resource with a bundler to one CommonJS file. TypeScript `import x = require('...')` and `import ... from` work when compiled by the `typescript` package, which emits CommonJS.

## Server API

| Area | Functions |
| --- | --- |
| Events | `on` / `AddEventHandler`, `onNet` / `RegisterNetEvent`, `off` / `RemoveEventHandler`, `emit` / `TriggerEvent`, `emitNet` / `TriggerClientEvent(name, target, ...args)` (`-1` for everyone), `CancelEvent`, `WasEventCanceled`, `source` |
| Exports | `exports('name', fn)` to export; `exports.other_resource.name(...args)` to call |
| Commands | `RegisterCommand(name, (source, args, raw) => {}, restricted)` |
| Players | `GetPlayers`, `GetNumPlayerIndices`, `GetPlayerFromIndex`, `GetPlayerIdentifiers`, `GetNumPlayerIdentifiers`, `GetPlayerIdentifier`, `DropPlayer` |
| State | `GlobalState.key`, `Player(id).state.key`, `Entity(id).state.key`; assign to write, or `.state.set(key, value, replicated)` |
| Convars | `GetConvar`, `GetConvarInt`, `SetConvar`, `SetConvarReplicated` |
| Resources | `GetCurrentResourceName`, `GetInvokingResource`, `GetResourcePath`, `GetResourceState`, `LoadResourceFile` |
| Timing | `setTick` / `clearTick` (runs every server tick), `Wait(ms)` / `Delay(ms)` (promises), `GetGameTimer` |

Client-sent events reach only handlers registered with `onNet`. Names starting with `__am:` are reserved for the server.

Values crossing to other resources or to clients travel as JSON-like data: functions, `undefined` and cycles do not survive.

## How it works

The server talks to Node over its stdin and stdout. Reads (players, identifiers, convars, state bags) come from a copy the server refreshes every tick, so they cost nothing. Writes (events, state bags, convars, kicks) are applied on the server's next tick, in order.

Events, export calls and commands wait for Node to answer. A handler that runs longer than 5 seconds stops Node, and every Node resource must then be started again; the server log says so. Keep slow work `async`.

Exports from Node can call exports of Lua, JS and WASM resources. Lua resources cannot call Node exports yet; send an event instead.

## Not supported yet

- Client scripts in JavaScript.
- Deferrals in `playerConnecting`.
- Lua resources calling Node exports.
