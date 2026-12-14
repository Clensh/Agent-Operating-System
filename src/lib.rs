//! Shared services for Agent OS. The CLI, local tool protocol and console use the
//! same project and job primitives so their access rules stay consistent.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub mod project;

mod command;
pub mod console;
pub mod jobs;
pub mod protocol;
pub mod run;
pub mod system;
pub mod tools;
