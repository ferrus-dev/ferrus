//! Language servers: programs that know a language, asked over the Language Server Protocol.
//!
//! A server runs with the rights of the user, and may run code of the project: `rust-analyzer` runs
//! build scripts and macros. So none is started unless the user turned it on for the project.

mod completions;
mod known;
mod places;
mod process;
mod session;
mod wire;

pub(crate) use known::Server;
pub(crate) use places::Places;
pub(crate) use session::{Change, Question, Session, Texts};
