//! # phoenixcord-host
//!
//! The plugin host: it discovers plugin `cdylib`s, loads them, checks their ABI
//! version, drives their lifecycle, and routes events between them. It is
//! deliberately independent of Discord — it links only against the stable
//! [`phoenixcord_plugin_api`] and can run (and be tested) as a plain process.
//! The piece that places this host inside the real client is a separate layer
//! and is not part of this crate.
//!
//! ```no_run
//! use phoenixcord_host::PluginHost;
//!
//! let mut host = PluginHost::new();
//! host.load_file("target/debug/libhello.dylib").unwrap();
//! host.start_all();
//! host.emit("message:create", r#"{"content":"hi"}"#);
//! host.stop_all();
//! ```

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::ffi::{c_void, OsStr};
use std::fmt;
use std::path::{Path, PathBuf};

use libloading::{Library, Symbol};
use phoenixcord_plugin_api as api;

/// The platform-native extension for a plugin dynamic library.
pub const PLUGIN_EXTENSION: &str = if cfg!(target_os = "macos") {
    "dylib"
} else if cfg!(target_os = "windows") {
    "dll"
} else {
    "so"
};

/// Errors that can occur loading or starting a plugin.
#[derive(Debug)]
pub enum LoadError {
    /// The dynamic library could not be opened or lacked the entry symbol.
    Library(libloading::Error),
    /// The entry symbol returned null.
    NullDecl,
    /// The plugin's ABI version does not match the host's.
    AbiMismatch { plugin: u32, host: u32 },
    /// A plugin with this id is already loaded.
    DuplicateId(String),
    /// A filesystem error while scanning a plugin directory.
    Io(String),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            LoadError::Library(e) => write!(f, "could not load plugin library: {e}"),
            LoadError::NullDecl => write!(f, "plugin entry point returned null"),
            LoadError::AbiMismatch { plugin, host } => write!(
                f,
                "plugin ABI version {plugin} is incompatible with host ABI version {host}"
            ),
            LoadError::DuplicateId(id) => write!(f, "a plugin with id '{id}' is already loaded"),
            LoadError::Io(msg) => write!(f, "{msg}"),
        }
    }
}

impl std::error::Error for LoadError {}

impl From<libloading::Error> for LoadError {
    fn from(e: libloading::Error) -> Self {
        LoadError::Library(e)
    }
}

/// Plugin metadata, copied out of the plugin's `PluginDecl` at load time so the
/// host never has to read back across the borrowed `Str` pointers later.
#[derive(Clone, Debug)]
pub struct PluginInfo {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub authors: String,
}

/// Per-plugin host state, pointed at by `HostApi::ctx`.
///
/// Box-allocated so its address is stable while handed to the plugin. Interior
/// mutability via `RefCell` because the plugin calls back into `subscribe` and
/// `set_setting` (which mutate) through a shared `*mut`.
struct HostState {
    id: String,
    /// Where this plugin's settings file lives, or `None` for in-memory-only.
    data_dir: Option<PathBuf>,
    /// Per-plugin key/value settings. Values are arbitrary UTF-8.
    settings: RefCell<BTreeMap<String, String>>,
    subscribers: RefCell<Vec<(String, *mut c_void, api::EventCallback)>>,
}

impl HostState {
    fn log(&self, level: u32, msg: &str) {
        let level = match level {
            api::LOG_ERROR => "ERROR",
            api::LOG_WARN => "WARN",
            api::LOG_INFO => "INFO",
            api::LOG_DEBUG => "DEBUG",
            api::LOG_TRACE => "TRACE",
            _ => "?",
        };
        println!("[{}] {level}: {msg}", self.id);
    }

    /// Write the current settings to disk, if persistence is configured.
    /// Failures are logged, never fatal — a plugin losing a settings write
    /// should not take the client down.
    fn persist(&self) {
        let Some(dir) = &self.data_dir else { return };
        if let Err(e) = std::fs::create_dir_all(dir) {
            self.log(api::LOG_WARN, &format!("cannot create data dir: {e}"));
            return;
        }
        let path = settings_file(dir, &self.id);
        let obj: serde_json::Map<String, serde_json::Value> = self
            .settings
            .borrow()
            .iter()
            .map(|(k, v)| (k.clone(), serde_json::Value::String(v.clone())))
            .collect();
        let json = serde_json::to_string_pretty(&serde_json::Value::Object(obj))
            .unwrap_or_else(|_| "{}".to_owned());
        if let Err(e) = std::fs::write(&path, json) {
            self.log(api::LOG_WARN, &format!("failed to persist settings: {e}"));
        }
    }
}

/// Settings filename for a plugin id, sanitized so an unusual id can't escape
/// the data directory.
fn settings_file(dir: &Path, id: &str) -> PathBuf {
    let safe: String = id
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' })
        .collect();
    dir.join(format!("{safe}.json"))
}

/// Load a plugin's persisted settings, returning an empty map if there is no
/// data directory, no file yet, or the file is unreadable/invalid.
fn load_settings(data_dir: &Option<PathBuf>, id: &str) -> BTreeMap<String, String> {
    let mut map = BTreeMap::new();
    let Some(dir) = data_dir else { return map };
    let Ok(text) = std::fs::read_to_string(settings_file(dir, id)) else {
        return map;
    };
    if let Ok(serde_json::Value::Object(obj)) = serde_json::from_str::<serde_json::Value>(&text) {
        for (k, v) in obj {
            if let serde_json::Value::String(s) = v {
                map.insert(k, s);
            }
        }
    }
    map
}

// --- HostApi function-pointer implementations ------------------------------
//
// These are the concrete services behind the `HostApi` vtable handed to each
// plugin. `ctx` is always the plugin's `HostState`.

extern "C" fn host_log(ctx: *mut c_void, level: u32, msg: api::Str) {
    let state = unsafe { &*(ctx as *const HostState) };
    let msg = unsafe { msg.as_str() };
    state.log(level, msg);
}

extern "C" fn host_subscribe(
    ctx: *mut c_void,
    event: api::Str,
    user: *mut c_void,
    cb: api::EventCallback,
) {
    let state = unsafe { &*(ctx as *const HostState) };
    let event = unsafe { event.as_str() }.to_owned();
    state.subscribers.borrow_mut().push((event, user, cb));
}

extern "C" fn host_emit(ctx: *mut c_void, event: api::Str, payload: api::Str) {
    let state = unsafe { &*(ctx as *const HostState) };
    let event = unsafe { event.as_str() };
    // Clone the matching callbacks out before invoking, so a handler that
    // subscribes during dispatch cannot invalidate the iterator.
    let targets: Vec<(*mut c_void, api::EventCallback)> = state
        .subscribers
        .borrow()
        .iter()
        .filter(|(name, _, _)| name == event)
        .map(|(_, user, cb)| (*user, *cb))
        .collect();
    for (user, cb) in targets {
        cb(user, payload);
    }
}

extern "C" fn host_get_setting(
    ctx: *mut c_void,
    key: api::Str,
    user: *mut c_void,
    cb: api::SettingCallback,
) {
    let state = unsafe { &*(ctx as *const HostState) };
    let key = unsafe { key.as_str() };
    // Copy the value out from under the borrow before invoking the callback, so
    // a callback that re-enters settings can't trip the RefCell.
    let value = state.settings.borrow().get(key).cloned();
    match value {
        Some(v) => cb(user, true, api::Str::from_str(&v)),
        None => cb(user, false, api::Str::empty()),
    }
}

extern "C" fn host_set_setting(ctx: *mut c_void, key: api::Str, value: api::Str) {
    let state = unsafe { &*(ctx as *const HostState) };
    let key = unsafe { key.as_str() }.to_owned();
    let value = unsafe { value.as_str() }.to_owned();
    state.settings.borrow_mut().insert(key, value);
    state.persist();
}

extern "C" fn host_remove_setting(ctx: *mut c_void, key: api::Str) {
    let state = unsafe { &*(ctx as *const HostState) };
    let key = unsafe { key.as_str() };
    let removed = state.settings.borrow_mut().remove(key).is_some();
    if removed {
        state.persist();
    }
}

/// One loaded plugin, owning everything that must outlive it.
///
/// Field drop order is declaration order, so `library` (last) is unloaded only
/// after `Drop` has run `stop`/`destroy` on the instance.
struct LoadedPlugin {
    info: PluginInfo,
    decl: *const api::PluginDecl,
    instance: *mut c_void,
    running: bool,
    /// Boxed so its address is stable while the plugin holds `&HostApi`.
    _host_api: Box<api::HostApi>,
    /// Boxed so `HostApi::ctx` stays valid; must outlive `_host_api`'s use.
    _state: Box<HostState>,
    /// Kept alive last; unloaded after the instance is destroyed. Never read
    /// directly — its sole job is to keep the plugin's code mapped until `Drop`
    /// has finished running `stop`/`destroy`.
    #[allow(dead_code)]
    library: Library,
}

impl LoadedPlugin {
    fn start(&mut self) {
        if self.running {
            return;
        }
        let decl = unsafe { &*self.decl };
        (decl.start)(self.instance, &*self._host_api as *const api::HostApi);
        self.running = true;
    }

    fn stop(&mut self) {
        if !self.running {
            return;
        }
        let decl = unsafe { &*self.decl };
        (decl.stop)(self.instance, &*self._host_api as *const api::HostApi);
        self.running = false;
    }

    fn emit(&self, event: &str, payload: &str) {
        let api = &*self._host_api;
        (api.emit)(api.ctx, api::Str::from_str(event), api::Str::from_str(payload));
    }
}

impl Drop for LoadedPlugin {
    fn drop(&mut self) {
        self.stop();
        let decl = unsafe { &*self.decl };
        (decl.destroy)(self.instance);
        self.instance = std::ptr::null_mut();
        // `library` drops after this, unloading the code last.
    }
}

/// Owns and manages every loaded plugin.
#[derive(Default)]
pub struct PluginHost {
    plugins: BTreeMap<String, LoadedPlugin>,
    /// Base directory for persisted per-plugin settings. `None` keeps settings
    /// in memory only (they vanish when the host drops).
    data_dir: Option<PathBuf>,
}

impl PluginHost {
    /// A host with in-memory-only settings (nothing is written to disk).
    pub fn new() -> Self {
        Self::default()
    }

    /// A host that persists each plugin's settings under `dir` as
    /// `<plugin-id>.json`.
    pub fn with_data_dir(dir: impl Into<PathBuf>) -> Self {
        Self {
            plugins: BTreeMap::new(),
            data_dir: Some(dir.into()),
        }
    }

    /// Load a single plugin `cdylib` from a file path.
    pub fn load_file(&mut self, path: impl AsRef<Path>) -> Result<PluginInfo, LoadError> {
        let path = path.as_ref();

        // Safety: loading arbitrary native code is inherently unsafe; the host
        // trusts the operator's plugin directory the same way any app trusts
        // its own plugins folder.
        let library = unsafe { Library::new(path)? };

        let entry: Symbol<extern "C" fn() -> *const api::PluginDecl> =
            unsafe { library.get(api::PLUGIN_ENTRY_SYMBOL)? };

        let decl_ptr = entry();
        if decl_ptr.is_null() {
            return Err(LoadError::NullDecl);
        }
        let decl = unsafe { &*decl_ptr };

        if decl.abi_version != api::PHOENIXCORD_ABI_VERSION {
            return Err(LoadError::AbiMismatch {
                plugin: decl.abi_version,
                host: api::PHOENIXCORD_ABI_VERSION,
            });
        }

        let info = PluginInfo {
            id: unsafe { decl.id.as_str() }.to_owned(),
            name: unsafe { decl.name.as_str() }.to_owned(),
            version: unsafe { decl.version.as_str() }.to_owned(),
            description: unsafe { decl.description.as_str() }.to_owned(),
            authors: unsafe { decl.authors.as_str() }.to_owned(),
        };

        if self.plugins.contains_key(&info.id) {
            return Err(LoadError::DuplicateId(info.id));
        }

        let mut state = Box::new(HostState {
            id: info.id.clone(),
            data_dir: self.data_dir.clone(),
            settings: RefCell::new(load_settings(&self.data_dir, &info.id)),
            subscribers: RefCell::new(Vec::new()),
        });
        let ctx = &mut *state as *mut HostState as *mut c_void;

        let host_api = Box::new(api::HostApi {
            abi_version: api::PHOENIXCORD_ABI_VERSION,
            ctx,
            log: host_log,
            subscribe: host_subscribe,
            emit: host_emit,
            get_setting: host_get_setting,
            set_setting: host_set_setting,
            remove_setting: host_remove_setting,
        });

        // Create the instance now; the Box ordering above guarantees `state`
        // and `host_api` outlive it (both drop after `library` in field order
        // is handled by Drop, and both outlive every start/stop call).
        let instance = (decl.create)();

        let loaded = LoadedPlugin {
            info: info.clone(),
            decl: decl_ptr,
            instance,
            running: false,
            _host_api: host_api,
            _state: state,
            library,
        };

        self.plugins.insert(info.id.clone(), loaded);
        Ok(info)
    }

    /// Load every plugin `cdylib` found directly inside `dir`.
    pub fn load_dir(&mut self, dir: impl AsRef<Path>) -> Vec<Result<PluginInfo, LoadError>> {
        let dir = dir.as_ref();
        let mut results = Vec::new();
        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) => {
                results.push(Err(LoadError::Io(format!(
                    "cannot read plugin dir {}: {e}",
                    dir.display()
                ))));
                return results;
            }
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.extension().and_then(OsStr::to_str) == Some(PLUGIN_EXTENSION) {
                results.push(self.load_file(path));
            }
        }
        results
    }

    /// Start a single plugin by id.
    pub fn start(&mut self, id: &str) -> bool {
        match self.plugins.get_mut(id) {
            Some(p) => {
                p.start();
                true
            }
            None => false,
        }
    }

    /// Start every loaded plugin that is not already running.
    pub fn start_all(&mut self) {
        for p in self.plugins.values_mut() {
            p.start();
        }
    }

    /// Stop a single plugin by id.
    pub fn stop(&mut self, id: &str) -> bool {
        match self.plugins.get_mut(id) {
            Some(p) => {
                p.stop();
                true
            }
            None => false,
        }
    }

    /// Stop every running plugin.
    pub fn stop_all(&mut self) {
        for p in self.plugins.values_mut() {
            p.stop();
        }
    }

    /// Emit an event to every plugin that subscribed to it. In the embedded
    /// build, the core calls this to forward client activity (message created,
    /// channel switched, …) to plugins.
    pub fn emit(&self, event: &str, payload: &str) {
        for p in self.plugins.values() {
            p.emit(event, payload);
        }
    }

    /// Metadata for every loaded plugin, in id order.
    pub fn plugins(&self) -> impl Iterator<Item = &PluginInfo> {
        self.plugins.values().map(|p| &p.info)
    }

    /// Number of loaded plugins.
    pub fn len(&self) -> usize {
        self.plugins.len()
    }

    pub fn is_empty(&self) -> bool {
        self.plugins.is_empty()
    }
}

/// Resolve a path that may be a single plugin file or a directory of them.
pub fn resolve_targets(path: &Path) -> Vec<PathBuf> {
    if path.is_dir() {
        std::fs::read_dir(path)
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().and_then(OsStr::to_str) == Some(PLUGIN_EXTENSION))
            .collect()
    } else {
        vec![path.to_path_buf()]
    }
}
