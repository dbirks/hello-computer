//! `hello-core` — pure-Rust core engine for `hello-computer` v3.
//!
//! Holds the upstream `Accio-org/SkyCUA` v1 wire client, 9-frame history & stall
//! routing tracker, typed event bus, deterministic safety gate, episode loop,
//! flight recorder, MiniCPM-o 5.5 / PTT voice controllers, and cross-platform
//! OS traits with zero WebKit2GTK / GTK linkage.

pub mod config;
pub mod core;
pub mod platform;
