# Phoenixcord

A plugin framework for Discord's native (Rust / GPUI) desktop client, codenamed
Project Phoenix. Phoenixcord is to the native client roughly what
[Vencord](https://github.com/Vendicated/Vencord) is to the Electron client — a
way to run community plugins — but the ground underneath is completely
different, and that shapes the whole design.

## Why this is not Vencord

Vencord works because the Electron client is a web app: its UI is the DOM, so a
mod can inject CSS and patch JavaScript modules at runtime. The native Phoenix
client has **no DOM, no JavaScript, and no CSS**. It is a single compiled Rust
binary rendering its UI through GPUI. There is nothing to `document.head` a
stylesheet into.

So Phoenixcord splits cleanly into two layers:

| Layer | What it does | Status in this repo |
| --- | --- | --- |
| **Framework** | A stable ABI, an SDK, a plugin host, and the docs — everything needed to *write*, *load*, and *run* plugins. General-purpose, builds and tests as a normal Rust workspace. | **Built here.** |
| **Loader** | The platform-specific mechanism that gets the host running inside the real client process. | **Out of scope for this repo.** |

This repository is the **framework**. It is deliberately self-contained: it
depends only on `libloading` and compiles and runs on its own, with no copy of
Discord involved. You can develop and test every plugin against the standalone
host binary.

## Workspace layout

```
phoenixcord/
├─ crates/
│  ├─ plugin-api/   The stable C-ABI contract shared by host and plugins.
│  ├─ events/       Versioned event names + payload schemas (serde), shared by
│                   host and plugins. Its own version line, separate from the ABI.
│  ├─ plugin-sdk/   Safe Rust wrapper + the define_plugin! macro (what authors use).
│  └─ host/         The plugin host (discovery, loading, versioning, lifecycle,
│                   event bus) + a standalone `phoenixcord-host` test runner.
├─ plugins/
│  └─ hello/        A minimal example plugin.
└─ docs/
   └─ plugin-guide.md   How to write a plugin.
```

## The design in one minute

- **A hand-rolled C ABI (`plugin-api`).** Rust has no stable ABI between
  separately compiled libraries, so a plugin can't hand the host a `String` or a
  trait object. Everything that crosses the boundary is `#[repr(C)]`: integers,
  raw pointers, `extern "C"` function pointers, and a borrowed `(ptr, len)`
  string type. A single `ABI_VERSION` constant gates compatibility — a mismatch
  is a clean rejection, never a crash.
- **An SDK that hides all of that (`plugin-sdk`).** You implement a `Plugin`
  trait (`start` / `stop`) and call `define_plugin!`. No `unsafe`, no raw
  pointers. Panics are caught at every ABI boundary so a buggy plugin can't take
  the host down.
- **A host that owns lifecycle and routing (`host`).** It loads each plugin
  `cdylib`, checks its ABI version, constructs the services vtable, and drives
  `create → start → stop → destroy`. Plugins talk to the outside world only
  through a small services API: **logging**, a **named event bus**, and a
  **persisted per-plugin key/value store**.
- **Events instead of CSS.** Because there's no DOM to patch, plugins observe
  and react through **typed** events the core emits — `host.on_event::<MessageCreate>(..)`
  hands your closure a parsed struct, not a JSON string. Payload schemas live in
  the shared `events` crate and are versioned independently of the ABI, with
  every field defaulting so old and new peers interoperate. Theming will be a
  dedicated event/contract namespace rather than injected stylesheets — see the
  plugin guide.

## Try it

```sh
cargo build
# load the example plugin into the standalone host and send it one event
./target/debug/phoenixcord-host \
    ./target/debug/libphoenixcord_plugin_hello.dylib \
    "message:create" '{"author_name":"ada","content":"hey there"}'
```

You should see the plugin start, log `client:ready` with the ABI and event
schema versions, receive the typed message event, and stop cleanly — persisting
its counters under `.phoenixcord-data/`.

## Status

Early infrastructure. The framework (ABI, SDK, host, docs) is usable now. The
plugin-facing API surface — which events exist, their payload schemas, and the
theming contract — will grow with real plugins. See
[`docs/plugin-guide.md`](docs/plugin-guide.md) to start writing one.

## License

GPL-3.0-or-later.
