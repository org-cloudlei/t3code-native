//! This app's own updates, as the Electron shell's `electron-updater` gives them: the same feeds
//! (`latest*.yml`), track, download checks and installs, so one release pipeline serves both
//! clients. With no feed configured the updater stays off and never wakes.

pub mod download;
pub mod feed;
pub mod install;
pub mod logic;
pub mod machine;
pub mod package;
pub mod semver;
pub mod service;
mod yaml;

#[cfg(test)]
mod tests;

pub use service::{global, init};
