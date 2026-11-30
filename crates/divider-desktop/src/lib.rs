//! Divider desktop client: the GPUI terminal view spike (spec 001).
//!
//! Platform-independent modules (terminal engine, palette, replay, workloads, benchmark
//! statistics and report, command line) build without the `gui` feature so the Linux build
//! host can test them; the GPUI application is behind `gui`.

pub mod bench;
pub mod cli;
pub mod palette;
pub mod remote;
pub mod replay;
pub mod terminal;
pub mod workloads;

#[cfg(feature = "gui")]
pub mod ui;
