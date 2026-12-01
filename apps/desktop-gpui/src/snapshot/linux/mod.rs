//! The Linux Wayland backends: the GNOME extension, KDE, Hyprland, Niri, and the XDG portal.

pub mod capture;
pub mod dbus;
pub mod exec;
#[cfg(test)]
pub mod fake;
pub mod feedback;
pub mod gnome;
pub mod hyprland;
pub mod kde;
pub mod niri;
pub mod niri_shortcut;
pub mod portal_shortcut;
pub mod session;
