//! # phoenixcord-events
//!
//! The event catalog: the names of the events the core emits, and the
//! `#[repr]`-free, serde-serializable **payload schemas** that travel with
//! them. Both the host (which emits) and plugins (which subscribe) depend on
//! this one crate, so the contract between them is defined in exactly one
//! place.
//!
//! ## Relationship to the ABI
//!
//! This is a **separate** version line from `PHOENIXCORD_ABI_VERSION`. The ABI
//! version governs the binary layout of the host/plugin vtable; this
//! [`EVENTS_SCHEMA_VERSION`] governs the *shape of event payloads*, which cross
//! the boundary as UTF-8 JSON strings, not as C structs. They move
//! independently: you can add an event without touching the ABI.
//!
//! ## Compatibility rules
//!
//! Payloads are JSON. To stay compatible across versions:
//!
//! - **Every field is `#[serde(default)]`.** A plugin built against an older
//!   catalog still deserializes a newer payload (extra fields are ignored by
//!   serde), and a newer plugin reading an older payload gets defaults for
//!   fields that didn't exist yet. Missing data is never a hard parse error.
//! - **Snowflake IDs are `String`s**, matching Discord's own API, so 64-bit
//!   values never lose precision if a payload passes through a JS layer.
//! - Bump [`EVENTS_SCHEMA_VERSION`] only for a *breaking* change (removing or
//!   repurposing a field). Purely additive changes do not require a bump.

use serde::{Deserialize, Serialize};

/// Version of this event catalog. See the module docs for when to bump it.
pub const EVENTS_SCHEMA_VERSION: u32 = 1;

/// Canonical event names. Use these constants rather than string literals so a
/// rename is a compile error, not a silent miss.
pub mod names {
    pub const CLIENT_READY: &str = "client:ready";
    pub const MESSAGE_CREATE: &str = "message:create";
    pub const MESSAGE_UPDATE: &str = "message:update";
    pub const MESSAGE_DELETE: &str = "message:delete";
    pub const CHANNEL_SELECT: &str = "channel:select";
}

/// Binds a payload type to its event name, so the SDK's typed subscribe/emit
/// helpers can infer the channel from the type alone:
/// `host.on_event::<MessageCreate>(..)`.
pub trait Event: Serialize + for<'de> Deserialize<'de> {
    /// The event name this payload travels on (one of [`names`]).
    const NAME: &'static str;
}

/// Emitted once after the host has started its plugins, announcing the versions
/// a plugin is running against. A good place to gate features on capability.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ClientReady {
    /// The host's `PHOENIXCORD_ABI_VERSION`.
    #[serde(default)]
    pub abi_version: u32,
    /// This crate's [`EVENTS_SCHEMA_VERSION`] as seen by the host.
    #[serde(default)]
    pub events_schema_version: u32,
    /// Human-readable client/build identifier.
    #[serde(default)]
    pub client_version: String,
}

impl Event for ClientReady {
    const NAME: &'static str = names::CLIENT_READY;
}

/// A message was created.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MessageCreate {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub channel_id: String,
    /// Absent for DMs.
    #[serde(default)]
    pub guild_id: Option<String>,
    #[serde(default)]
    pub author_id: String,
    #[serde(default)]
    pub author_name: String,
    #[serde(default)]
    pub content: String,
}

impl Event for MessageCreate {
    const NAME: &'static str = names::MESSAGE_CREATE;
}

/// A message was edited.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MessageUpdate {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub channel_id: String,
    #[serde(default)]
    pub content: String,
}

impl Event for MessageUpdate {
    const NAME: &'static str = names::MESSAGE_UPDATE;
}

/// A message was deleted.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MessageDelete {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub channel_id: String,
}

impl Event for MessageDelete {
    const NAME: &'static str = names::MESSAGE_DELETE;
}

/// The user switched to a different channel.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ChannelSelect {
    #[serde(default)]
    pub channel_id: String,
    /// Absent for DMs.
    #[serde(default)]
    pub guild_id: Option<String>,
}

impl Event for ChannelSelect {
    const NAME: &'static str = names::CHANNEL_SELECT;
}
