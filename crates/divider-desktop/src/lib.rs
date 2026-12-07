//! Divider desktop client: the GPUI workspace (spec 001, redesigned in spec 008).
//!
//! Platform-independent modules (terminal engine, colours and glass model, roster, demo
//! workspace, settings, replay, workloads, benchmark statistics and report, command line, key
//! vault flows, host preferences and host flows) build without the `gui` feature so the Linux
//! build host can test them; the GPUI application is behind `gui`.

pub mod bench;
pub mod changes;
pub mod cli;
pub mod demo;
pub mod editor;
pub mod files;
pub mod glass;
pub mod history;
pub mod hostprefs;
pub mod hosts_flow;
pub mod keys;
pub mod palette;
pub mod panes;
pub mod paste;
pub mod ports;
pub mod preview;
pub mod remote;
pub mod replay;
pub mod roster;
pub mod settings;
pub mod tasks_flow;
pub mod terminal;
pub mod updater;
pub mod vault_flow;
pub mod windowing;
pub mod workloads;

#[cfg(feature = "gui")]
pub mod ui;
