# Node.js resources: restart, hot reload and isolation

For developers of server resources that run on Node.js (`allow_node_resources`, see
[MODDING_SDK.md](MODDING_SDK.md) section 5). Code lives in `crates/americasm-script-node`
(`src/lib.rs` for the server side, `src/bootstrap.js` for the Node side).

## One process per resource

Each Node resource runs in its own `node` process, started when the resource starts and stopped
when it stops. Everything JavaScript keeps belongs to that process:

- global variables and `globalThis` properties,
- the `require` cache and loaded ES modules,
- timers, intervals and `setTick` handlers,
- open sockets, servers and pending promises,
- changes to built-ins (`Object.prototype` and so on).

Event handlers, commands and exports a script registers live in the resource's Lua state, which is
also dropped when the resource stops.

Files of one resource share one global scope (as Lua files of one resource do). Two resources
never share anything in JavaScript, even when they `require` the same file by its absolute path:
each process loads its own copy. They talk only through events, exports and State Bags.

`require` in a listed `.js` / `.ts` script resolves from the resource's folder, not from the
script's own folder: in `server/main.js`, write `require('./lib/util.cjs')` for
`<resource>/lib/util.cjs`.

## Restarting a resource

`restart <name>` (console or admin panel) stops the resource, then starts it from the files on
disk. Stopping sends `onResourceStop`, then closes the process; starting launches a new process
that loads every script and module again. Nothing of the old code survives: there is no module
cache to clear and no handler or timer to unregister by hand.

- `stop <name>` / `start <name>` do the same in two steps.
- `ensure <name>` starts a resource that is not running; it leaves a running one alone.
- `refresh` only rescans the resources folder for new or changed manifests; it restarts nothing.

Put cleanup that must happen outside the process (a file to flush, a remote session to close) in
an `onResourceStop` handler:

```js
on('onResourceStop', (name) => {
  if (name === GetCurrentResourceName()) saveCache();
});
```

## Hot reload

With `hot_reload = true` under `[resources]` in `server.toml` (or the `--dev` flag, or the admin
panel toggle) the server restarts a running resource shortly after a file in its folder changes.
Node resources use the same watcher as Lua resources: hidden files and `node_modules` are not
watched, so run `restart <name>` after changing installed packages. npm runs only when a resource
with a `package.json` has no `node_modules` folder yet.

A resource that writes files into its own folder restarts itself each time it does so while hot
reload is on. Keep data files outside the resource folder.

## Failures

- An exception thrown by a timer, a tick or a promise is written to the server log; the resource
  keeps running.
- An exception thrown by an event handler or export goes back to the caller as an error.
- An exception while the scripts load fails the start of that resource only.
- If a script ends its own process (`process.exit()`), the bootstrap tells the server before it
  exits, so the server stops waiting on it at once. The log says the process exited; calls into
  the resource fail until it is restarted. Other resources are not affected.

Node has no sandbox and the Lua watchdog cannot interrupt it: a script that blocks its event loop
(an endless loop) makes each call into it wait for the call timeout (10 s). Restart the resource
to recover.

## Tests

`crates/americasm-script-node/tests/reload.rs` checks that a restart runs edited scripts and
modules with fresh globals and drops the old handlers, exports and timers, that two resources share
no globals, module state or prototype changes, and that a resource whose process exits fails fast
without stopping another. The tests need Node.js 22 or newer; set `AMERICASM_NODE_TESTS=1` to make
a missing Node a failure instead of a skip.
