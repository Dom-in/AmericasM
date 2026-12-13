# `example-typed-events`

Reference AmericasM v2 resource demonstrating **F12 Optional Typed Network Events**:

- Declares `shop:purchase` (`c2s`, v2 with `min_version = 1`, payload & collection caps, nested `meta` object, `enum` payment field) and `shop:receipt` (`s2c`, v1, `require_version_envelope = true`) in [`resource.toml`](resource.toml).
- Ships generated LuaLS-annotated bindings ([`shared/events_gen.lua`](shared/events_gen.lua)) and TypeScript bindings ([`shared/events_gen.ts`](shared/events_gen.ts)).
- Demonstrates that typed event validation enforces payload structure, types, bounds, direction, and version **before** server handlers run, while [`server/main.lua`](server/main.lua) still performs authoritative catalog pricing and ACE permission (`shop.vip`) checks.
