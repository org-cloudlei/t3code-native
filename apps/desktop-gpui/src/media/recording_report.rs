//! `BrowserProfileReporter`: agents record pages in the environment's own browser
//! (`preview_recording_start` drives it over CDP and encodes there), so every environment that
//! runs one hears this client's browser profiles and `browserRecordingFrameRate`. A server
//! forgets them when it restarts, so a new config is reported to again.

use crate::environment::EnvId;
use crate::state::Stores;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;

struct Reporter {
    stores: Stores,
    /// What each environment last heard, with the config it ran then.
    reported: HashMap<EnvId, (Value, Value)>,
    _subscriptions: Vec<Subscription>,
}

/// Holds the reporter for the app's life.
struct Global_(#[allow(dead_code)] Entity<Reporter>);
impl Global for Global_ {}

/// `startBrowserProfileReporting`, once per app.
pub fn start(stores: &Stores, cx: &mut App) {
    if cx.try_global::<Global_>().is_some() {
        return;
    }
    let reporter = cx.new(|cx: &mut Context<Reporter>| {
        let subscriptions = vec![
            cx.observe(&stores.environments, |this, _, cx| this.report(cx)),
            cx.observe(&stores.prefs, |this, _, cx| this.report(cx)),
        ];
        Reporter {
            stores: stores.clone(),
            reported: HashMap::new(),
            _subscriptions: subscriptions,
        }
    });
    cx.set_global(Global_(reporter.clone()));
    reporter.update(cx, |this, cx| this.report(cx));
}

/// `ProfileReport` from the client settings, with their defaults.
pub fn report_input(client: &serde_json::Map<String, Value>) -> Value {
    let profiles = client.get("browserProfiles").filter(|p| p.is_array()).cloned().unwrap_or_else(|| json!([]));
    let default = client.get("browserDefaultProfileId").filter(|p| p.is_string()).cloned().unwrap_or_else(|| json!("default"));
    let rate = client
        .get("browserRecordingFrameRate")
        .and_then(Value::as_u64)
        .filter(|rate| [30, 60].contains(rate))
        .unwrap_or(30);
    json!({"profiles": profiles, "defaultProfileId": default, "recordingFrameRate": rate})
}

/// `takeDueProfileReports`: the environments that haven't heard `input` with their current
/// config; ones no longer operable are forgotten, so they hear it again when they return.
pub fn due(reported: &mut HashMap<EnvId, (Value, Value)>, targets: &[(EnvId, Value)], input: &Value) -> Vec<EnvId> {
    reported.retain(|env, _| targets.iter().any(|(target, _)| target == env));
    let mut due = Vec::new();
    for (env, config) in targets {
        if reported.get(env).is_some_and(|(seen, heard)| seen == config && heard == input) {
            continue;
        }
        reported.insert(env.clone(), (config.clone(), input.clone()));
        due.push(env.clone());
    }
    due
}

impl Reporter {
    fn report(&mut self, cx: &mut Context<Self>) {
        let input = report_input(&self.stores.prefs.read(cx).prefs.client);
        let targets: Vec<(EnvId, Value)> = self
            .stores
            .environments
            .read(cx)
            .configs
            .iter()
            .filter(|(env, _)| self.stores.client.is_connected(env))
            .filter_map(|(env, config)| {
                let config = &config.read(cx).config;
                config.capability("serverBrowser").then(|| (env.clone(), config.raw.clone()))
            })
            .collect();
        for env in due(&mut self.reported, &targets, &input) {
            self.stores.client.on(&env).call("preview.reportProfiles", input.clone());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{EnvId, due, report_input};
    use serde_json::json;
    use std::collections::HashMap;

    #[test]
    fn reports_go_once_per_config_and_input() {
        let client = serde_json::Map::new();
        let input = report_input(&client);
        assert_eq!(input, json!({"profiles": [], "defaultProfileId": "default", "recordingFrameRate": 30}));
        let mut reported = HashMap::new();
        let (a, b) = (EnvId::new("a"), EnvId::new("b"));
        let targets = vec![(a.clone(), json!({"v": 1})), (b.clone(), json!({"v": 1}))];
        assert_eq!(due(&mut reported, &targets, &input), vec![a.clone(), b.clone()]);
        assert!(due(&mut reported, &targets, &input).is_empty());
        let restarted = vec![(a.clone(), json!({"v": 2}))];
        assert_eq!(due(&mut reported, &restarted, &input), vec![a.clone()]);
        assert!(!reported.contains_key(&b));
        let mut faster = serde_json::Map::new();
        faster.insert("browserRecordingFrameRate".into(), json!(60));
        assert_eq!(due(&mut reported, &restarted, &report_input(&faster)), vec![a]);
    }
}
