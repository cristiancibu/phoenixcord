//! A minimal Phoenixcord plugin, kept deliberately small as the canonical
//! example. It logs on start, subscribes to typed events from the catalog, and
//! persists a running total on stop. Build it with
//! `cargo build -p phoenixcord-plugin-hello` and load the resulting library
//! with `phoenixcord-host`.

use std::cell::Cell;
use std::rc::Rc;

use phoenixcord_plugin_sdk::events::{ChannelSelect, ClientReady, MessageCreate};
use phoenixcord_plugin_sdk::{define_plugin, Host, Plugin};

#[derive(Default)]
struct Hello {
    /// Messages seen this run. `Rc<Cell<_>>` because the closure handed to
    /// `on_event` must own its capture (`'static`), and we also read it in
    /// `stop`.
    messages_seen: Rc<Cell<u64>>,
}

impl Plugin for Hello {
    fn start(&mut self, host: &Host) {
        // Persisted across runs by the host: bump a launch counter.
        let launches = host.get_parsed::<u64>("launches").unwrap_or(0) + 1;
        host.set("launches", &launches.to_string());
        host.info(&format!("hello plugin started (launch #{launches})"));

        // Typed events: the payload arrives already parsed into a struct.
        host.on_event::<ClientReady, _>(|ready| {
            println!(
                "  hello: client ready — abi v{}, events schema v{}, build {}",
                ready.abi_version, ready.events_schema_version, ready.client_version
            );
        });

        let counter = Rc::clone(&self.messages_seen);
        host.on_event::<MessageCreate, _>(move |msg| {
            counter.set(counter.get() + 1);
            let who = if msg.author_name.is_empty() {
                &msg.author_id
            } else {
                &msg.author_name
            };
            println!(
                "  hello saw message #{} from {}: {}",
                counter.get(),
                who,
                truncate(&msg.content, 80)
            );
        });

        host.on_event::<ChannelSelect, _>(|sel| {
            println!("  hello: channel changed -> {}", sel.channel_id);
        });
    }

    fn stop(&mut self, host: &Host) {
        // Now that `stop` gets the host (ABI v3), fold this run's count into a
        // persisted all-time total, and log through the host.
        let run = self.messages_seen.get();
        let total = host.get_parsed::<u64>("messages_total").unwrap_or(0) + run;
        host.set("messages_total", &total.to_string());
        host.info(&format!("stopping; {run} message(s) this run, {total} all-time"));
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
    description: "Minimal example plugin: typed events, lifecycle, persisted counters.",
    authors: "Phoenixcord",
    plugin: Hello,
}
