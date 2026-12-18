//! Standalone Phoenixcord plugin host.
//!
//! A development harness that loads plugins and drives their lifecycle without
//! the real client, so the framework can be built, run and tested on its own:
//!
//! ```text
//! phoenixcord-host <plugin.dylib | plugin-dir> [event payload]
//! ```
//!
//! It loads the target(s), starts them, optionally emits one event, then stops
//! and unloads cleanly.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use phoenixcord_host::PluginHost;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);

    let target = match args.next() {
        Some(t) => t,
        None => {
            eprintln!(
                "usage: phoenixcord-host <plugin.{ext} | plugin-dir> [event [payload]]",
                ext = phoenixcord_host::PLUGIN_EXTENSION
            );
            return ExitCode::from(2);
        }
    };
    let event = args.next();
    let payload = args.next().unwrap_or_default();

    // Persist settings so you can watch them survive across runs. Override the
    // location with PHOENIXCORD_DATA_DIR.
    let data_dir = std::env::var_os("PHOENIXCORD_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".phoenixcord-data"));
    println!("data dir: {}", data_dir.display());

    let mut host = PluginHost::with_data_dir(&data_dir);
    let path = Path::new(&target);

    let results = if path.is_dir() {
        host.load_dir(path)
    } else {
        vec![host.load_file(path)]
    };

    let mut any_loaded = false;
    for result in results {
        match result {
            Ok(info) => {
                any_loaded = true;
                println!(
                    "loaded  {} v{} ({}) — {}",
                    info.id, info.version, info.authors, info.description
                );
            }
            Err(e) => eprintln!("failed to load plugin: {e}"),
        }
    }

    if !any_loaded {
        eprintln!("no plugins loaded");
        return ExitCode::FAILURE;
    }

    println!("---- starting {} plugin(s) ----", host.len());
    host.start_all();

    // Announce versions to plugins, exactly as the embedded host would.
    let ready = phoenixcord_events::ClientReady {
        abi_version: phoenixcord_plugin_api::PHOENIXCORD_ABI_VERSION,
        events_schema_version: phoenixcord_events::EVENTS_SCHEMA_VERSION,
        client_version: "standalone-host".to_owned(),
    };
    host.emit(
        phoenixcord_events::names::CLIENT_READY,
        &serde_json::to_string(&ready).unwrap_or_default(),
    );

    if let Some(event) = event {
        println!("---- emitting event '{event}' ----");
        host.emit(&event, &payload);
    }

    println!("---- stopping ----");
    host.stop_all();

    ExitCode::SUCCESS
}
