//! Shared services for Agent OS. The CLI, local tool protocol and console use the
//! same project and job primitives so their access rules stay consistent.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");
pub mod project;

pub mod console;
pub mod jobs;
pub mod protocol;
pub mod system;
pub mod tools;
