//! Where microphone audio may go (`speech/voiceConsent.ts`). Audio leaves this device only for
//! the destination chosen in Voice settings, and each recording is bound to the act of consent
//! that allowed it. The grants live in their own file, as the web keeps them apart from the
//! client settings, so restoring device defaults leaves them alone.

use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::path::PathBuf;

/// `AudioDestination`: an environment, a cloud provider through one, or `device`, Apple Speech
/// on this Mac (`voice::apple_speech`), which stays out of the shared contract.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Destination {
    Device,
    #[serde(rename_all = "camelCase")]
    Environment { environment_id: String },
    #[serde(rename_all = "camelCase")]
    Cloud {
        environment_id: String,
        provider: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        model: Option<String>,
    },
}

impl Destination {
    pub fn environment_id(&self) -> Option<&str> {
        match self {
            Destination::Environment { environment_id }
            | Destination::Cloud { environment_id, .. } => Some(environment_id),
            Destination::Device => None,
        }
    }

    pub fn cloud(&self) -> Option<(super::speech::CloudProvider, Option<&str>)> {
        match self {
            Destination::Cloud { provider, model, .. } => {
                Some((super::speech::CloudProvider::parse(provider)?, model.as_deref()))
            }
            Destination::Environment { .. } | Destination::Device => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Grant {
    pub id: String,
    pub destination: Destination,
}

/// Never chosen (first-run setup is offered), turned off, or a grant.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Choice {
    #[default]
    Unset,
    Off,
    Granted(Grant),
}

impl Choice {
    pub fn grant(&self) -> Option<&Grant> {
        match self {
            Choice::Granted(grant) => Some(grant),
            _ => None,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Grants {
    pub audio: Choice,
    /// `t3code:voice-cleanup-grant:v1`: transcript cleanup is a separate opt-in.
    pub cleanup: Option<String>,
}

fn path() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("T3CODE_GPUI_PREFS_DIR") {
        return Some(PathBuf::from(dir).join("voice-consent.json"));
    }
    Some(dirs::config_dir()?.join("t3code-gpui").join("voice-consent.json"))
}

impl Grants {
    pub fn parse(value: &Value) -> Self {
        let audio = match value.get("audio") {
            Some(Value::String(off)) if off == "off" => Choice::Off,
            Some(grant @ Value::Object(_)) => serde_json::from_value(grant.clone())
                .map(Choice::Granted)
                .unwrap_or_default(),
            _ => Choice::Unset,
        };
        Self {
            audio,
            cleanup: value.get("cleanup").and_then(Value::as_str).map(str::to_owned),
        }
    }

    pub fn to_value(&self) -> Value {
        let audio = match &self.audio {
            Choice::Unset => Value::Null,
            Choice::Off => Value::String("off".into()),
            Choice::Granted(grant) => serde_json::to_value(grant).unwrap_or(Value::Null),
        };
        serde_json::json!({"audio": audio, "cleanup": self.cleanup})
    }

    pub fn load() -> Self {
        path()
            .and_then(|p| std::fs::read(p).ok())
            .and_then(|bytes| serde_json::from_slice::<Value>(&bytes).ok())
            .map(|value| Self::parse(&value))
            .unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = path() else { return };
        if let Some(dir) = path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(bytes) = serde_json::to_vec_pretty(&self.to_value()) {
            let _ = std::fs::write(path, bytes);
        }
    }

    /// `chooseAudioDestination`: a fresh grant, so a reselected destination is a new consent.
    pub fn choose(&mut self, destination: Option<Destination>) {
        self.audio = match destination {
            Some(destination) => Choice::Granted(Grant {
                id: crate::client::new_id(),
                destination,
            }),
            None => Choice::Off,
        };
    }

    /// `chooseTranscriptCleanup`.
    pub fn choose_cleanup(&mut self, enabled: bool) {
        self.cleanup = enabled.then(crate::client::new_id);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn grants_round_trip_in_the_web_shape() {
        let mut grants = Grants::default();
        assert_eq!(grants.audio, Choice::Unset);
        grants.choose(Some(Destination::Cloud {
            environment_id: "env".into(),
            provider: "openrouter".into(),
            model: Some("openai/whisper-1".into()),
        }));
        let value = grants.to_value();
        assert_eq!(value["audio"]["destination"]["kind"], "cloud");
        assert_eq!(value["audio"]["destination"]["environmentId"], "env");
        assert_eq!(Grants::parse(&value), grants);
        let first = grants.audio.grant().unwrap().id.clone();
        grants.choose(grants.audio.grant().map(|g| g.destination.clone()));
        assert_ne!(grants.audio.grant().unwrap().id, first);
        grants.choose(Some(Destination::Device));
        assert_eq!(grants.to_value()["audio"]["destination"], json!({"kind": "device"}));
        assert_eq!(Grants::parse(&grants.to_value()), grants);
        grants.choose(None);
        assert_eq!(Grants::parse(&grants.to_value()).audio, Choice::Off);
        assert_eq!(Grants::parse(&json!({"audio": {"bogus": 1}})).audio, Choice::Unset);
    }
}
