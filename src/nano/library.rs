//! Shared runtime sources with a standalone composition, without HQ or project state.

mod coding;
mod commands;
mod compaction;
mod config;
mod context_request;
#[path = "conversation/projection.rs"]
pub(crate) mod conversation;
mod descriptors;
mod effect_recovery;
mod engine;
mod folding;
mod frontend;
mod instructions;
mod journal;
#[cfg(feature = "nano-mcp")]
mod mcp;
mod private;
mod provider;
mod providers;
mod replay;
mod session;
mod skills;
pub mod standalone;
mod tools;
pub(crate) mod wire;
mod working_set;
mod workspace;
