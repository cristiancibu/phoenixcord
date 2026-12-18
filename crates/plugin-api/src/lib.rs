//! # phoenixcord-plugin-api
//!
//! The stable, versioned C-ABI boundary shared between the Phoenixcord core
//! (the host) and plugins (separately compiled `cdylib`s).
//!
//! ## Why a hand-rolled C ABI?
//!
//! Rust has **no stable ABI** between independently compiled artifacts: a
//! plugin built with a different compiler version — or even the same compiler
//! on a different day — cannot safely exchange Rust types like `String`,
//! `Vec`, trait objects, or enums with the host. Everything that crosses the
//! boundary here is therefore `#[repr(C)]` and built only from:
//!
//! - integers and raw pointers,
//! - `extern "C"` function pointers,
//! - [`Str`] (a pointer + length pair) for borrowed UTF-8.
//!
//! No ownership is transferred across the boundary for string data: a [`Str`]
//! is only valid for the duration of the call it is passed to.
//!
//! Plugins never touch this crate directly — they use `phoenixcord-plugin-sdk`,
//! which wraps everything here in safe Rust. This crate is the contract the SDK
//! and the host both compile against.

#![deny(improper_ctypes_definitions)]

use core::ffi::c_void;

/// The ABI version the host and plugin must agree on.
///
/// Bump this whenever the layout of any type in this crate, or the meaning of
/// any field, changes. The host refuses to load a plugin whose
/// [`PluginDecl::abi_version`] does not match, which turns an ABI mismatch into
/// a clean "incompatible plugin" message instead of undefined behavior.
///
/// History:
/// - `1`: log + event bus.
/// - `2`: added per-plugin settings (`get_setting`/`set_setting`/`remove_setting`).
/// - `3`: `stop` now also receives the [`HostApi`], symmetric with `start`, so
///   a plugin can log and persist during teardown.
pub const PHOENIXCORD_ABI_VERSION: u32 = 3;

/// Log severity, passed to [`HostApi::log`]. Kept as a plain `u32` rather than a
/// `repr(C)` enum so that an out-of-range value from a future version is merely
/// unknown, never undefined behavior.
pub const LOG_ERROR: u32 = 0;
pub const LOG_WARN: u32 = 1;
pub const LOG_INFO: u32 = 2;
pub const LOG_DEBUG: u32 = 3;
pub const LOG_TRACE: u32 = 4;

/// A borrowed UTF-8 string slice, as a raw pointer + byte length.
///
/// `Str` is the only way text crosses the ABI boundary. It borrows: the bytes
/// it points at must stay valid and unchanged for as long as the receiver reads
/// them, which in practice means "for the duration of the call". The receiver
/// must not free them.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct Str {
    pub ptr: *const u8,
    pub len: usize,
}

impl Str {
    /// Build a `Str` borrowing a `'static` string (e.g. a string literal in a
    /// plugin's metadata). `const` so it can appear in a `static` initializer.
    pub const fn from_static(s: &'static str) -> Self {
        Self { ptr: s.as_ptr(), len: s.len() }
    }

    /// Build a `Str` borrowing any string slice. The slice must outlive every
    /// use of the returned `Str` by the callee.
    ///
    // Not `std::str::FromStr`: that trait is infallible-or-`Result`, owns its
    // output, and has no lifetime — this borrows the input, so the shapes don't
    // match. The name is still the clearest one for the job.
    #[allow(clippy::should_implement_trait)]
    pub fn from_str(s: &str) -> Self {
        Self { ptr: s.as_ptr(), len: s.len() }
    }

    /// An empty `Str`.
    pub const fn empty() -> Self {
        Self { ptr: core::ptr::null(), len: 0 }
    }

    /// View the bytes as `&str`.
    ///
    /// # Safety
    ///
    /// The caller guarantees `ptr`/`len` describe a live, unchanging,
    /// valid-UTF-8 region for the lifetime `'a`. A null `ptr` yields `""`.
    pub unsafe fn as_str<'a>(&self) -> &'a str {
        if self.ptr.is_null() || self.len == 0 {
            return "";
        }
        core::str::from_utf8_unchecked(core::slice::from_raw_parts(self.ptr, self.len))
    }
}

/// A callback the host invokes to deliver an event payload to a subscriber.
///
/// `user` is the opaque pointer the plugin passed to [`HostApi::subscribe`];
/// `payload` is borrowed for the duration of the call only.
pub type EventCallback = extern "C" fn(user: *mut c_void, payload: Str);

/// A callback the host invokes to hand back a looked-up setting value.
///
/// Used by [`HostApi::get_setting`] to avoid transferring ownership of string
/// data across the boundary: the host calls this synchronously, `found` says
/// whether the key existed, and `value` is borrowed for the duration of the
/// call only. The callee (the SDK) copies what it needs before returning.
pub type SettingCallback = extern "C" fn(user: *mut c_void, found: bool, value: Str);

/// The services the host exposes to a running plugin.
///
/// A `*const HostApi` is handed to each plugin at [`PluginDecl::start`]. Every
/// function takes `ctx` as its first argument — the host's own state pointer,
/// which the plugin passes back untouched. This is the plugin's entire view of
/// the outside world; it deliberately does **not** expose Discord internals,
/// only a transport (logging + an event bus) that higher layers ride on.
#[repr(C)]
pub struct HostApi {
    /// Must equal [`PHOENIXCORD_ABI_VERSION`]; lets a plugin double-check the
    /// host it was handed, symmetrically to the host's check of the plugin.
    pub abi_version: u32,

    /// Opaque host state. Pass it back as the first argument of every call
    /// below; never dereference it from the plugin side.
    pub ctx: *mut c_void,

    /// Write a line to the Phoenixcord log, tagged with the plugin's id.
    pub log: extern "C" fn(ctx: *mut c_void, level: u32, msg: Str),

    /// Subscribe `cb` to a named event. `user` is an opaque pointer handed back
    /// to `cb` on each delivery (the SDK uses it to find the Rust closure).
    pub subscribe: extern "C" fn(ctx: *mut c_void, event: Str, user: *mut c_void, cb: EventCallback),

    /// Emit an event to every current subscriber. `payload` is borrowed for the
    /// duration of the call.
    pub emit: extern "C" fn(ctx: *mut c_void, event: Str, payload: Str),

    /// Look up a persisted setting for this plugin. The host calls `cb`
    /// synchronously, exactly once, with whether `key` was found and (if so)
    /// its value borrowed for that call. Settings are namespaced per plugin, so
    /// a plugin only ever sees its own keys. (ABI v2)
    pub get_setting: extern "C" fn(ctx: *mut c_void, key: Str, user: *mut c_void, cb: SettingCallback),

    /// Store a setting for this plugin, overwriting any existing value. The host
    /// is responsible for persistence. Both `key` and `value` are borrowed for
    /// the duration of the call. (ABI v2)
    pub set_setting: extern "C" fn(ctx: *mut c_void, key: Str, value: Str),

    /// Delete a setting for this plugin. A no-op if the key is absent. (ABI v2)
    pub remove_setting: extern "C" fn(ctx: *mut c_void, key: Str),
}

/// What a plugin exports to the host: metadata plus its lifecycle entry points.
///
/// A plugin's single exported symbol, `phoenixcord_plugin`, returns a
/// `*const PluginDecl` pointing at a `'static` instance of this struct. The
/// `create` → `start` → `stop` → `destroy` function pointers are the plugin's
/// whole lifecycle; the host calls them in that order and never concurrently
/// for the same instance.
#[repr(C)]
pub struct PluginDecl {
    /// Must equal [`PHOENIXCORD_ABI_VERSION`]. Checked by the host before any
    /// other field is touched.
    pub abi_version: u32,

    /// Stable machine id, e.g. `"message-logger"`. Used for logging, settings
    /// keys, and enable/disable state.
    pub id: Str,
    /// Human-readable name.
    pub name: Str,
    /// Semver string, e.g. `"0.1.0"`.
    pub version: Str,
    /// One-line description.
    pub description: Str,
    /// Author(s), free-form.
    pub authors: Str,

    /// Allocate a plugin instance, returning an opaque pointer the host stores
    /// and threads back into the calls below. Returns null on failure.
    pub create: extern "C" fn() -> *mut c_void,
    /// Start the instance, handing it the [`HostApi`]. Called once after
    /// `create`. Must not unwind.
    pub start: extern "C" fn(instance: *mut c_void, host: *const HostApi),
    /// Stop the instance, handing it the [`HostApi`] again so it can log and
    /// persist settings during teardown. Called once before `destroy`. Must not
    /// unwind. (The `host` argument was added in ABI v3.)
    pub stop: extern "C" fn(instance: *mut c_void, host: *const HostApi),
    /// Free the instance. Called last; the instance pointer is dead afterward.
    pub destroy: extern "C" fn(instance: *mut c_void),
}

/// The name of the symbol every plugin `cdylib` must export.
///
/// The host looks this up with [`libloading`](https://docs.rs/libloading); the
/// SDK's `define_plugin!` macro generates it. The exported function has the
/// signature `extern "C" fn() -> *const PluginDecl`.
pub const PLUGIN_ENTRY_SYMBOL: &[u8] = b"phoenixcord_plugin\0";
