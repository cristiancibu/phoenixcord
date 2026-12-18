//! # phoenixcord-plugin-sdk
//!
//! The safe Rust surface for writing Phoenixcord plugins. You implement the
//! [`Plugin`] trait on your own type and hand it to [`define_plugin!`]; the
//! macro generates the `extern "C"` glue and the single exported symbol the
//! host looks for. You never write `unsafe` or touch a raw pointer.
//!
//! ```ignore
//! use phoenixcord_plugin_sdk::{define_plugin, Host, Plugin};
//!
//! #[derive(Default)]
//! struct Hello;
//!
//! impl Plugin for Hello {
//!     fn start(&mut self, host: &Host) {
//!         host.info("hello from a plugin");
//!         host.on("message:create", |payload| {
//!             // react to an event the core forwards
//!         });
//!     }
//! }
//!
//! define_plugin! {
//!     id: "hello",
//!     name: "Hello",
//!     version: "0.1.0",
//!     description: "Minimal example plugin.",
//!     authors: "you",
//!     plugin: Hello,
//! }
//! ```

use core::ffi::c_void;

/// Re-export of the raw ABI crate. The [`define_plugin!`] macro refers to it as
/// `$crate::api`; you generally do not need it directly.
pub use phoenixcord_plugin_api as api;

/// Re-export of the event catalog, so plugin authors can write
/// `use phoenixcord_plugin_sdk::events::MessageCreate;` without a second
/// direct dependency.
pub use phoenixcord_events as events;

/// Log levels, re-exported as an ergonomic enum. Converted to the ABI's `u32`
/// at the boundary.
#[derive(Clone, Copy, Debug)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl Level {
    fn as_u32(self) -> u32 {
        match self {
            Level::Error => api::LOG_ERROR,
            Level::Warn => api::LOG_WARN,
            Level::Info => api::LOG_INFO,
            Level::Debug => api::LOG_DEBUG,
            Level::Trace => api::LOG_TRACE,
        }
    }
}

/// A safe handle to the host, handed to your plugin in [`Plugin::start`].
///
/// It wraps the raw [`api::HostApi`] pointer and exposes only safe methods.
/// It is valid for the duration of the `start` call; do not stash the `Host`
/// itself across calls (register event handlers instead, which the host keeps
/// alive for you).
pub struct Host {
    api: *const api::HostApi,
}

impl Host {
    /// Wrap a raw host pointer. Called only by generated glue.
    ///
    /// # Safety
    ///
    /// `ptr` must be a valid `*const HostApi` that outlives this `Host`.
    #[doc(hidden)]
    pub unsafe fn from_raw(ptr: *const api::HostApi) -> Self {
        Self { api: ptr }
    }

    #[inline]
    fn api(&self) -> &api::HostApi {
        // Safety: constructed from a valid pointer by the generated glue, which
        // only ever passes the host's live HostApi.
        unsafe { &*self.api }
    }

    /// Write a log line at an explicit level.
    pub fn log(&self, level: Level, msg: &str) {
        let a = self.api();
        (a.log)(a.ctx, level.as_u32(), api::Str::from_str(msg));
    }

    pub fn error(&self, msg: &str) {
        self.log(Level::Error, msg);
    }
    pub fn warn(&self, msg: &str) {
        self.log(Level::Warn, msg);
    }
    pub fn info(&self, msg: &str) {
        self.log(Level::Info, msg);
    }
    pub fn debug(&self, msg: &str) {
        self.log(Level::Debug, msg);
    }
    pub fn trace(&self, msg: &str) {
        self.log(Level::Trace, msg);
    }

    /// Emit an event to every subscriber (including other plugins).
    pub fn emit(&self, event: &str, payload: &str) {
        let a = self.api();
        (a.emit)(a.ctx, api::Str::from_str(event), api::Str::from_str(payload));
    }

    /// Read a persisted setting for this plugin, returning `None` if unset.
    ///
    /// Settings are per-plugin and persisted by the host; values are arbitrary
    /// UTF-8 (store JSON if you need structure). Keep the setting callback in
    /// the ABI free of re-entrant settings calls — the host may hold a lock
    /// while it runs, so this method deliberately does nothing but copy out.
    pub fn get(&self, key: &str) -> Option<String> {
        extern "C" fn sink(user: *mut c_void, found: bool, value: api::Str) {
            // Safety: `user` is the &mut Option<String> we pass below; the host
            // invokes this synchronously, before `get` returns, so it is live.
            let slot = unsafe { &mut *(user as *mut Option<String>) };
            if found {
                *slot = Some(unsafe { value.as_str() }.to_owned());
            }
        }
        let mut slot: Option<String> = None;
        let a = self.api();
        (a.get_setting)(
            a.ctx,
            api::Str::from_str(key),
            &mut slot as *mut Option<String> as *mut c_void,
            sink,
        );
        slot
    }

    /// Read a setting, parsing it with [`str::parse`]; `None` if unset or if
    /// parsing fails.
    pub fn get_parsed<T: std::str::FromStr>(&self, key: &str) -> Option<T> {
        self.get(key).and_then(|s| s.parse().ok())
    }

    /// Store a setting, overwriting any existing value. Persisted by the host.
    pub fn set(&self, key: &str, value: &str) {
        let a = self.api();
        (a.set_setting)(a.ctx, api::Str::from_str(key), api::Str::from_str(value));
    }

    /// Delete a setting. No-op if absent.
    pub fn remove(&self, key: &str) {
        let a = self.api();
        (a.remove_setting)(a.ctx, api::Str::from_str(key));
    }

    /// Subscribe to a named event. The closure runs every time the core (or
    /// another plugin) emits `event`, receiving the payload as `&str`.
    ///
    /// The closure is boxed and handed to the host as an opaque pointer; the
    /// host owns it for the lifetime of the plugin. A panic inside the closure
    /// is caught at the boundary and logged, never allowed to cross back into
    /// the host.
    pub fn on<F>(&self, event: &str, handler: F)
    where
        F: FnMut(&str) + 'static,
    {
        // Double box: the outer box gives us a thin `*mut` to a fat
        // `dyn FnMut`, which is what we can round-trip through `*mut c_void`.
        type BoxedHandler = Box<dyn FnMut(&str)>;
        let boxed: Box<BoxedHandler> = Box::new(Box::new(handler));
        let user = Box::into_raw(boxed) as *mut c_void;

        extern "C" fn trampoline(user: *mut c_void, payload: api::Str) {
            // Safety: `user` is the pointer we leaked above; the host hands it
            // back unchanged. The payload is valid for this call only.
            let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                let handler = unsafe { &mut *(user as *mut Box<dyn FnMut(&str)>) };
                let s = unsafe { payload.as_str() };
                handler(s);
            }));
            if result.is_err() {
                eprintln!("[phoenixcord] plugin event handler panicked; ignored");
            }
        }

        let a = self.api();
        (a.subscribe)(a.ctx, api::Str::from_str(event), user, trampoline);
    }

    /// Subscribe to a typed event from the [`events`] catalog. The payload JSON
    /// is deserialized into `E` before your handler runs; the event name is
    /// taken from `E::NAME`, so there is no string to get wrong.
    ///
    /// A payload that fails to deserialize is logged and skipped — your handler
    /// only ever sees well-formed events.
    pub fn on_event<E, F>(&self, mut handler: F)
    where
        E: events::Event,
        F: FnMut(E) + 'static,
    {
        let name = E::NAME;
        self.on(name, move |payload| match serde_json::from_str::<E>(payload) {
            Ok(event) => handler(event),
            Err(e) => eprintln!("[phoenixcord] could not parse '{name}' payload: {e}"),
        });
    }

    /// Emit a typed event from the [`events`] catalog. The event name and JSON
    /// encoding are handled for you.
    pub fn emit_event<E: events::Event>(&self, event: &E) {
        match serde_json::to_string(event) {
            Ok(json) => self.emit(E::NAME, &json),
            Err(e) => eprintln!("[phoenixcord] could not serialize '{}' payload: {e}", E::NAME),
        }
    }
}

/// Implement this on your plugin type.
///
/// The type must be `Default`; the host constructs it with `Default::default()`
/// before calling [`start`](Plugin::start). Lifecycle calls never overlap for a
/// single instance, so `&mut self` access is exclusive.
pub trait Plugin: Default {
    /// Called once when the plugin is enabled. Register event handlers, kick
    /// off work, and log readiness here.
    fn start(&mut self, host: &Host);

    /// Called once when the plugin is disabled, before the instance is dropped.
    /// Receives the [`Host`] again so you can log and persist settings during
    /// teardown. Default is a no-op.
    fn stop(&mut self, host: &Host) {
        let _ = host;
    }
}

/// Generate the `extern "C"` glue and the exported `phoenixcord_plugin` symbol
/// for a type implementing [`Plugin`].
///
/// Every lifecycle entry point is wrapped in `catch_unwind` so a panic in
/// plugin code becomes a logged error rather than undefined behavior crossing
/// the ABI into the host.
#[macro_export]
macro_rules! define_plugin {
    (
        id: $id:expr,
        name: $name:expr,
        version: $version:expr,
        description: $description:expr,
        authors: $authors:expr,
        plugin: $ty:ty $(,)?
    ) => {
        /// Generated glue. One per cdylib.
        const _: () = {
            extern "C" fn create() -> *mut core::ffi::c_void {
                let instance: Box<$ty> = Box::new(<$ty as core::default::Default>::default());
                Box::into_raw(instance) as *mut core::ffi::c_void
            }

            extern "C" fn start(instance: *mut core::ffi::c_void, host: *const $crate::api::HostApi) {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    // Safety: `instance` came from `create`; `host` is the live
                    // HostApi the loader passes. Both outlive this call.
                    let plugin = unsafe { &mut *(instance as *mut $ty) };
                    let host = unsafe { $crate::Host::from_raw(host) };
                    <$ty as $crate::Plugin>::start(plugin, &host);
                }));
            }

            extern "C" fn stop(instance: *mut core::ffi::c_void, host: *const $crate::api::HostApi) {
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    let plugin = unsafe { &mut *(instance as *mut $ty) };
                    let host = unsafe { $crate::Host::from_raw(host) };
                    <$ty as $crate::Plugin>::stop(plugin, &host);
                }));
            }

            extern "C" fn destroy(instance: *mut core::ffi::c_void) {
                if !instance.is_null() {
                    // Safety: reclaim the Box `create` leaked; runs at most once.
                    unsafe { drop(Box::from_raw(instance as *mut $ty)) };
                }
            }

            // A `PluginDecl` holds raw pointers (into static string data), so it
            // is not `Sync` by default. Wrapping lets us place it in a `static`;
            // the pointers target `'static` read-only data, so sharing is sound.
            struct Decl($crate::api::PluginDecl);
            unsafe impl Sync for Decl {}

            static DECL: Decl = Decl($crate::api::PluginDecl {
                abi_version: $crate::api::PHOENIXCORD_ABI_VERSION,
                id: $crate::api::Str::from_static($id),
                name: $crate::api::Str::from_static($name),
                version: $crate::api::Str::from_static($version),
                description: $crate::api::Str::from_static($description),
                authors: $crate::api::Str::from_static($authors),
                create,
                start,
                stop,
                destroy,
            });

            #[no_mangle]
            pub extern "C" fn phoenixcord_plugin() -> *const $crate::api::PluginDecl {
                &DECL.0
            }
        };
    };
}
