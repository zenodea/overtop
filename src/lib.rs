pub mod actions;
pub mod cli;
pub mod codec;
pub mod command;
pub mod config;
pub mod detect;
#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "macos")]
mod macos;
pub mod model;
#[cfg(target_os = "linux")]
mod network;
#[cfg(target_os = "linux")]
mod privacy;
pub mod runtime;
pub mod store;
#[cfg(target_os = "linux")]
mod system;
pub mod terminal;
pub mod ui;
