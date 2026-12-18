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

    fn stop(&mut self) {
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
3. **stop(&mut self)** — disable: tear down. May be followed by another
   `start` if the user re-enables the plugin.
4. **destroy** — the instance is dropped.

`&mut self` gives you exclusive access in `start`/`stop`, so plugin state is
just normal struct fields.

## 3. React to events

The core emits named events as the user does things. Subscribe in `start`:

```rust
fn start(&mut self, host: &Host) {
    host.on("message:create", |payload| {
        // `payload` is a &str (JSON from the core). Parse it with serde, etc.
        println!("new message: {payload}");
    });
}
```

- `host.on(event, closure)` — the closure runs on every matching event. It must
  be `'static` (own its captures). To share state with `self`, capture an
  `Rc<RefCell<_>>`/`Rc<Cell<_>>` clone — see the `hello` plugin.
- `host.emit(event, payload)` — publish your own event; other plugins (and
  future core consumers) can subscribe to it.
- A panic inside a handler is caught and logged; it won't reach the host.

### Event naming

Events use a `domain:verb` convention. The payload is a UTF-8 string, by
convention JSON. The catalog grows alongside real plugins; early examples:

| Event | Payload (JSON) | Meaning |
| --- | --- | --- |
| `message:create` | `{ "content": "...", ... }` | A message was created. |
| `channel:select` | `{ "channel_id": "..." }` | The user switched channel. |

> These are illustrative. Payload schemas are versioned as part of the plugin
> contract, not frozen yet — pin the SDK version you build against.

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

> Settings are available via the `&Host` passed to `start`. `stop` currently
> has no host handle, so persist on change (as above) rather than on stop.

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
