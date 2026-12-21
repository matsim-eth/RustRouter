//! Routing algorithms grouped by travel mode.
pub mod car;
pub mod pt;

// Keep the original module paths available to existing Rust, Java and C bridge code.
pub use pt::*;
