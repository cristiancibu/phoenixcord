//! A minimal Phoenixcord plugin, kept deliberately small as the canonical
//! example. It logs on start, subscribes to a couple of events, and logs on
//! stop. Build it with `cargo build -p phoenixcord-plugin-hello` and load the
//! resulting library with `phoenixcord-host`.

use std::cell::Cell;
use std::rc::Rc;

use phoenixcord_plugin_sdk::{define_plugin, Host, Plugin};

#[derive(Default)]
struct Hello {
    /// A tiny bit of state, to show instances persist across the lifecycle and
    /// are shared with event handlers. `Rc<Cell<_>>` because the closure we
    /// hand to `host.on` must own its capture (`'static`).
    messages_seen: Rc<Cell<u64>>,
}

impl Plugin for Hello {
    fn start(&mut self, host: &Host) {
        // Persisted across runs by the host: read the previous launch count,
        // bump it, store it back.
        let launches = host.get_parsed::<u64>("launches").unwrap_or(0) + 1;
        host.set("launches", &launches.to_string());
        host.info(&format!("hello plugin started (launch #{launches})"));

        let counter = Rc::clone(&self.messages_seen);
        host.on("message:create", move |payload| {
            counter.set(counter.get() + 1);
            // In a real plugin you'd parse `payload` (JSON from the core) and
            // act on it. Here we just count and echo.
            println!(
                "  hello saw message #{}: {}",
                counter.get(),
                truncate(payload, 80)
            );
        });

        host.on("channel:select", |payload| {
            println!("  hello: channel changed -> {}", truncate(payload, 80));
        });
    }

    fn stop(&mut self) {
        // No host handle in `stop`; log via plain stdout. The counter shows our
        // state survived from `start`.
        println!(
            "[hello] stopping; saw {} message(s)",
            self.messages_seen.get()
        );
    }
}

fn truncate(s: &str, max: usize) -> &str {
    match s.char_indices().nth(max) {
        Some((idx, _)) => &s[..idx],
        None => s,
    }
}

define_plugin! {
    id: "hello",
    name: "Hello",
    version: "0.1.0",
    description: "Minimal example plugin: logs lifecycle and counts messages.",
    authors: "Phoenixcord",
    plugin: Hello,
}
