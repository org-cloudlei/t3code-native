//! Voice dictation: microphone capture, the environment's speech routes and live stream, the
//! consent that binds them, and the one dictation session every editor shares. The pills and
//! dialogs are in `ui::composer::voice`; Voice settings in `ui::settings::voice`.

pub mod apple_speech;
pub mod capture;
pub mod consent;
pub mod microphones;
pub mod session;
pub mod speech;
pub mod state;
pub mod stream;
pub mod wire;

#[cfg(test)]
mod tests;

use crate::state::Stores;
use crate::ui::settings::client_default;
use gpui_kit::App;
use serde_json::Value;

pub use session::VoiceSession;

/// A client setting, its default when unset.
pub fn client(stores: &Stores, key: &str, cx: &App) -> Value {
    crate::ui::settings::client_value(&stores.prefs.read(cx).prefs, key)
}

/// `updateClientSettings` for one key; the default is stored as no value.
pub fn set_client(stores: &Stores, key: &str, value: Value, cx: &mut App) {
    stores.prefs.update(cx, |store, cx| {
        store.update(
            |prefs| {
                if value == client_default(key) {
                    prefs.client.remove(key);
                } else {
                    prefs.client.insert(key.into(), value);
                }
            },
            cx,
        )
    });
}
