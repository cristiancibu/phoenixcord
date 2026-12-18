# Writing a Phoenixcord plugin

This guide walks through building a plugin from an empty folder to a loaded,
running library. You only ever write safe Rust against the SDK.

> **Mental model.** A Phoenixcord plugin is a Rust `cdylib` that exports one
> symbol. The host loads it, checks that it was built against a compatible ABI,
> and drives its lifecycle. Your plugin sees the outside world through a small
> `Host` handle: it can log, and it can publish/subscribe to named events.

## 1. Create the crate

```sh
cargo new --lib my-plugin
```

In `Cargo.toml`, make it a `cdylib` and depend on the SDK:

```toml
[lib]
crate-type = ["cdylib"]

[dependencies]
phoenixcord-plugin-sdk = { git = "https://github.com/phoenixcord/phoenixcord" }
```

(While developing inside this workspace, use a `path` dependency instead.)

## 2. Implement the `Plugin` trait

```rust
use phoenixcord_plugin_sdk::{define_plugin, Host, Plugin};

#[derive(Default)]
struct MyPlugin;

impl Plugin for MyPlugin {
    fn start(&mut self, host: &Host) {
        host.info("my-plugin started");
    }

    fn stop(&mut self, host: &Host) {
        // optional; default is a no-op
    }
}

define_plugin! {
    id: "my-plugin",          // stable machine id, used for logs & settings
    name: "My Plugin",
    version: "0.1.0",
    description: "Does a thing.",
    authors: "you",
    plugin: MyPlugin,
}
```

That's a complete plugin. `define_plugin!` generates the `extern "C"` glue and
the exported `phoenixcord_plugin` symbol; you never see it.

### Lifecycle

The host calls, in order and never concurrently for one instance:

1. **create** — `MyPlugin::default()` builds the instance.
2. **start(&mut self, host)** — enable: register handlers, start work.
3. **stop(&mut self, host)** — disable: tear down, log, persist. May be
   followed by another `start` if the user re-enables the plugin.
4. **destroy** — the instance is dropped.

`&mut self` gives you exclusive access in `start`/`stop`, so plugin state is
just normal struct fields. Both get the `&Host`, so you can read/write settings
and log on either side.

## 3. React to events

The core emits events as the user does things. The ergonomic way to subscribe is
**typed**: you name a payload type from the [`events`] catalog and the SDK hands
your closure an already-parsed struct.

```rust
use phoenixcord_plugin_sdk::events::{MessageCreate, ChannelSelect};

fn start(&mut self, host: &Host) {
    host.on_event::<MessageCreate, _>(|msg| {
        // `msg` is a MessageCreate struct — no JSON parsing in your code.
        println!("{} said: {}", msg.author_id, msg.content);
    });

    host.on_event::<ChannelSelect, _>(|sel| {
        println!("switched to channel {}", sel.channel_id);
    });
}
```

- `host.on_event::<E, _>(closure)` — subscribe to event type `E`; the event name
  comes from `E::NAME`, so there's no string to mistype. A payload that fails to
  deserialize is logged and skipped — your closure only sees valid events.
- `host.emit_event(&e)` — publish a typed event; the name and JSON are handled
  for you.
- Closures must be `'static` (own their captures). To share state with `self`,
  capture an `Rc<RefCell<_>>`/`Rc<Cell<_>>` clone — see the `hello` plugin.
- A panic inside a handler is caught and logged; it won't reach the host.

If you need the raw transport, `host.on(name, |payload: &str| ...)` and
`host.emit(name, payload)` are still there — `on_event`/`emit_event` are thin
wrappers over them.

### The event catalog

Event names and payload schemas live in one shared crate, `phoenixcord-events`
(re-exported as `phoenixcord_plugin_sdk::events`). Current catalog:

| Type | Name | Meaning |
| --- | --- | --- |
| `ClientReady` | `client:ready` | Host started; carries `abi_version`, `events_schema_version`, `client_version`. |
| `MessageCreate` | `message:create` | A message was created. |
| `MessageUpdate` | `message:update` | A message was edited. |
| `MessageDelete` | `message:delete` | A message was deleted. |
| `ChannelSelect` | `channel:select` | The user switched channel. |

**Versioning & compatibility.** The payload catalog has its own version,
`EVENTS_SCHEMA_VERSION`, *separate* from the ABI version — adding an event
doesn't touch the ABI. Every payload field is `#[serde(default)]` and unknown
fields are ignored, so an older plugin reading a newer payload (or vice-versa)
degrades gracefully instead of erroring. Snowflake IDs are `String`s, matching
Discord's API. Bump `EVENTS_SCHEMA_VERSION` only for breaking changes; read
`ClientReady` if you want to gate behaviour on what the host supports.

## 4. Persist settings

The host gives each plugin a private key/value store. Keys and values are
strings — store JSON if you need structure. Values persist across restarts
(the host owns where and how).

```rust
fn start(&mut self, host: &Host) {
    // read previous value, defaulting if unset
    let launches = host.get_parsed::<u64>("launches").unwrap_or(0) + 1;
    host.set("launches", &launches.to_string());
    host.info(&format!("launch #{launches}"));

    // structured config via JSON
    host.set("config", r#"{"compact":true}"#);
    if let Some(cfg) = host.get("config") {
        // parse cfg with serde_json in your plugin
    }

    host.remove("stale_key");
}
```

- `get(key) -> Option<String>` / `get_parsed::<T>(key) -> Option<T>`
- `set(key, value)` — overwrites; persisted immediately
- `remove(key)` — no-op if absent

Settings are **namespaced per plugin** (by your `id`), so you never collide with
another plugin's keys. In the standalone host they're written to
`<data-dir>/<id>.json`; `data-dir` defaults to `.phoenixcord-data` and is
overridable with the `PHOENIXCORD_DATA_DIR` environment variable.

> Settings are available via the `&Host` passed to both `start` and `stop`, so
> you can persist on change or fold state into a total during teardown — the
> `hello` plugin does the latter.

## 5. Logging

`host.error / warn / info / debug / trace` each take a `&str` and are tagged
with your plugin id in the Phoenixcord log. Prefer these over `println!` so
output is routed consistently once the host runs inside the client.

## 6. Build and run

```sh
cargo build
```

Load it into the standalone host (no client needed) to test:

```sh
# macOS: lib<name>.dylib   Linux: lib<name>.so   Windows: <name>.dll
phoenixcord-host ./target/debug/libmy_plugin.dylib "message:create" '{"content":"hi"}'
```

The host also accepts a **directory**, loading every plugin library in it.

## Theming — the "CSS equivalent"

On the Electron client you themed Discord by injecting CSS. The native client
has no CSS to inject, so Phoenixcord does not expose one. Instead, theming is
planned as a **structured contract**: the core publishes the active theme and
accepts override events on a `theme:*` namespace, and a theming plugin supplies
values (colors, spacing tokens) rather than raw stylesheets. This keeps plugins
decoupled from the client's internal view code, which is the only way a plugin
can survive client updates. The event bus in this repo is the transport that
contract will ride on; the token schema is still being designed.

## Rules of the road

- **Keep the ABI boundary clean.** You never cross it by hand — stay in the SDK.
  If you find yourself reaching for the `plugin-api` crate directly, that's a
  sign the SDK is missing something; open an issue.
- **Don't block.** Handlers run on the host's thread. Do slow work elsewhere.
- **Build against a pinned SDK version.** The `ABI_VERSION` must match the host;
  a mismatch means the host refuses to load you (with a clear message), which is
  the intended behavior, not a bug.
- **Expect to be unloaded.** `stop` must fully undo what `start` did.
