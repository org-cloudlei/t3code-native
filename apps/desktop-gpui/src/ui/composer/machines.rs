//! `@` machines: `matchComposerEnvironmentItems` (`client-runtime/src/composerThreadItems.ts`)
//! over this client's environments and those the composer's environment links to
//! (`useLinkedEnvironments`), and the chip a pick attaches (`environmentContextRecord`).

use super::ComposerView;
use super::search::{Trigger, TriggerKind};
use crate::environment::EnvId;
use crate::model::prompt::{context_reference, kind_scoped_id, record_reference, sanitize_label};
use crate::model::str_field;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::time::{Duration, Instant};

/// How long a `peerLinks.names` answer stands; links made elsewhere are not pushed.
const NAMES_TTL: Duration = Duration::from_secs(5 * 60);

/// `ComposerEnvironmentItem`.
#[derive(Clone, Debug, PartialEq)]
pub struct Machine {
    pub environment_id: String,
    pub label: String,
    /// `EnvironmentMachineKind`.
    pub machine: String,
}

/// `matchComposerEnvironmentItems`: the client's machines and the linked-only ones whose name
/// holds the query, never the composer's own. A bare `@` offers none.
pub fn match_machines(
    environments: &[Machine],
    linked: &[(String, String)],
    environment_id: &str,
    query: &str,
) -> Vec<Machine> {
    let query = query.trim().to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let linked_only = linked
        .iter()
        .filter(|(id, _)| !environments.iter().any(|e| e.environment_id == *id))
        .map(|(id, label)| Machine {
            environment_id: id.clone(),
            label: label.clone(),
            machine: "server".into(),
        });
    environments
        .iter()
        .cloned()
        .chain(linked_only)
        .filter(|e| e.environment_id != environment_id && e.label.to_lowercase().contains(&query))
        .collect()
}

/// `environmentContextRecord`.
pub fn environment_record(environment_id: &str, label: &str) -> Value {
    json!({
        "version": 1,
        "kind": "environment",
        "contextId": kind_scoped_id("environment", environment_id),
        "label": sanitize_label(label, "environment"),
        "environmentId": environment_id,
    })
}

/// `linkedEnvironmentNames`: each link named as this client names the machine, else as the
/// link does.
fn linked_names(links: &Value, environments: &[Machine]) -> Vec<(String, String)> {
    links
        .get("links")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|link| {
            let id = str_field(link, "environmentId")?;
            let label = environments
                .iter()
                .find(|e| e.environment_id == id)
                .map_or_else(|| str_field(link, "label").unwrap_or_default(), |e| e.label.as_str());
            Some((id.to_owned(), label.to_owned()))
        })
        .collect()
}

/// `peerLinks.names` per environment, and when each was asked.
#[derive(Default)]
pub(super) struct LinkedNames {
    names: HashMap<EnvId, (Instant, Option<Value>)>,
    tasks: HashMap<EnvId, Task<()>>,
}

/// Where `@` thread candidates may come from: the composer's environment, and the machines it
/// links to by this client's names for them.
pub(super) struct MentionPlaces {
    here: EnvId,
    here_id: String,
    pub(super) linked: Vec<(String, String)>,
    servers: HashMap<EnvId, String>,
}

impl MentionPlaces {
    pub(super) fn place(&self, thread: &crate::model::shell::ThreadShell) -> Option<crate::model::palette::MentionPlace> {
        use crate::model::palette::MentionPlace;
        if thread.environment_id == self.here {
            return Some(MentionPlace { environment_id: self.here_id.clone(), machine: None });
        }
        let id = self.servers.get(&thread.environment_id)?;
        let (_, name) = self.linked.iter().find(|(linked, _)| linked == id)?;
        Some(MentionPlace { environment_id: id.clone(), machine: Some(name.clone()) })
    }
}

/// The server's own id for an environment of this client.
fn server_id(view: &crate::environment::store::EnvironmentView) -> String {
    view.environment
        .as_ref()
        .and_then(|e| str_field(e, "environmentId"))
        .map_or_else(|| view.id.as_str().to_owned(), str::to_owned)
}

impl ComposerView {
    /// The client's environments as `@` candidates (`useEnvironmentIdentities` with
    /// `useEnvironmentMachines`).
    fn known_machines(&self, cx: &App) -> Vec<Machine> {
        self.stores
            .environment_views(cx)
            .iter()
            .map(|view| Machine {
                environment_id: server_id(view),
                label: view.label.clone(),
                machine: view.machine.to_owned(),
            })
            .collect()
    }

    /// The composer environment's server id, which its records and links name.
    pub(super) fn composer_environment_id(&self, cx: &App) -> String {
        self.stores
            .view_config(cx)
            .read(cx)
            .config
            .raw
            .pointer("/environment/environmentId")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned()
    }

    /// `offersLinkedEnvironments` for the composer's environment.
    fn offers_machines(&self, cx: &App) -> bool {
        let config = &self.stores.view_config(cx).read(cx).config;
        config.capability("peerLinks")
            && config.settings.get("linkedEnvironmentsEnabled").and_then(Value::as_bool) == Some(true)
    }

    /// The machines the composer's environment links to, as last asked (`useLinkedEnvironments`).
    pub(super) fn linked_machines(&self, cx: &App) -> Vec<(String, String)> {
        if !self.offers_machines(cx) {
            return Vec::new();
        }
        let environments = self.known_machines(cx);
        self.linked_names
            .names
            .get(&self.stores.view_env(cx))
            .and_then(|(_, value)| value.as_ref())
            .map(|value| linked_names(value, &environments))
            .unwrap_or_default()
    }

    pub(super) fn mention_places(&self, cx: &App) -> MentionPlaces {
        MentionPlaces {
            here: self.stores.view_env(cx),
            here_id: self.composer_environment_id(cx),
            linked: self.linked_machines(cx),
            servers: self.stores.environment_views(cx).iter().map(|view| (view.id.clone(), server_id(view))).collect(),
        }
    }

    /// `@` machine items; an answer to an agent's question carries thread links, not machines.
    pub(super) fn machine_items(&mut self, trigger: &Trigger, cx: &mut Context<Self>) -> Vec<Machine> {
        if trigger.kind != TriggerKind::Path
            || trigger.query.trim().is_empty()
            || self.has_question(cx)
            || !self.offers_machines(cx)
        {
            return Vec::new();
        }
        let environments = self.known_machines(cx);
        let env = self.stores.view_env(cx);
        let stale = self
            .linked_names
            .names
            .get(&env)
            .is_none_or(|(asked, _)| asked.elapsed() >= NAMES_TTL);
        if stale && !self.linked_names.tasks.contains_key(&env) {
            let reply = self.stores.client.on(&env).call_with_reply("peerLinks.names", json!({}));
            let owned = env.clone();
            let task = cx.spawn(async move |this, cx| {
                let result = reply.recv().await;
                let _ = this.update(cx, |this, cx| {
                    this.linked_names.tasks.remove(&owned);
                    let value = result.ok().and_then(Result::ok);
                    this.linked_names.names.insert(owned, (Instant::now(), value));
                    this.refresh_menu(cx);
                });
            });
            self.linked_names.tasks.insert(env.clone(), task);
        }
        let linked = self
            .linked_names
            .names
            .get(&env)
            .and_then(|(_, value)| value.as_ref())
            .map(|value| linked_names(value, &environments))
            .unwrap_or_default();
        match_machines(&environments, &linked, &self.composer_environment_id(cx), &trigger.query)
    }

    /// A machine pick: the chip's reference in place of the trigger, and its record in the draft.
    pub(super) fn insert_machine(
        &mut self,
        trigger: &Trigger,
        machine: &Machine,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if trigger.kind != TriggerKind::Path {
            return;
        }
        let record = environment_record(&machine.environment_id, &machine.label);
        let Some((context_id, kind, label)) = record_reference(&record) else {
            return;
        };
        let records = self.thread_contexts.entry(self.route_key.clone()).or_default();
        if !records
            .iter()
            .any(|r| r.get("contextId").and_then(Value::as_str) == Some(&context_id))
        {
            records.push(record);
        }
        let replacement = format!("{} ", context_reference(&kind, &context_id, &label));
        let text = self.input.read(cx).value().to_string();
        let end = super::search::replacement_end(&text, trigger.end, &replacement);
        self.replace_range(trigger.start, end, &replacement, window, cx);
    }

    /// What a machine chip shows: the name this client knows the machine by, and its kind.
    pub(super) fn machine_chip(&self, record: &Value, cx: &App) -> (String, String) {
        let id = str_field(record, "environmentId").unwrap_or_default();
        let known = self
            .stores
            .environment_views(cx)
            .into_iter()
            .find(|view| server_id(view) == id);
        let label = known
            .as_ref()
            .map(|view| view.label.trim().to_owned())
            .filter(|label| !label.is_empty())
            .or_else(|| str_field(record, "label").map(str::to_owned))
            .unwrap_or_default();
        (label, known.map_or("server", |view| view.machine).to_owned())
    }
}

#[cfg(test)]
mod tests {
    use super::{Machine, environment_record, linked_names, match_machines};
    use crate::model::prompt::{kind_scoped_id, record_reference};
    use serde_json::json;

    fn machines() -> Vec<Machine> {
        [("env-here", "Laptop", "laptop"), ("env-vps", "Hetzner VPS", "cloud"), ("env-mini", "Mac mini", "mac-mini")]
            .into_iter()
            .map(|(id, label, machine)| Machine {
                environment_id: id.into(),
                label: label.into(),
                machine: machine.into(),
            })
            .collect()
    }

    #[test]
    fn offers_the_other_machines_matching_the_query() {
        let found = match_machines(&machines(), &[], "env-here", "  vps ");
        assert_eq!(
            found,
            [Machine {
                environment_id: "env-vps".into(),
                label: "Hetzner VPS".into(),
                machine: "cloud".into()
            }]
        );
        assert!(match_machines(&machines(), &[], "env-here", "lap").is_empty());
        assert!(match_machines(&machines(), &[], "env-here", "").is_empty());
    }

    #[test]
    fn offers_linked_machines_this_client_is_not_paired_with() {
        let linked = vec![("env-here".into(), "Laptop".into()), ("env-build".into(), "buildbox".into())];
        let found = match_machines(&[], &linked, "env-here", "build");
        assert_eq!(found.len(), 1);
        assert_eq!((found[0].environment_id.as_str(), found[0].machine.as_str()), ("env-build", "server"));
        let linked = vec![("env-vps".into(), "Hetzner VPS".into())];
        let kinds: Vec<String> = match_machines(&machines(), &linked, "env-here", "vps")
            .into_iter()
            .map(|m| m.machine)
            .collect();
        assert_eq!(kinds, ["cloud"]);
    }

    #[test]
    fn links_take_this_clients_names() {
        let links = json!({"links": [
            {"environmentId": "env-vps", "label": "vps-1"},
            {"environmentId": "env-build", "label": "buildbox"}
        ]});
        assert_eq!(
            linked_names(&links, &machines()),
            [("env-vps".to_owned(), "Hetzner VPS".to_owned()), ("env-build".to_owned(), "buildbox".to_owned())]
        );
    }

    #[test]
    fn a_pick_attaches_one_record_per_machine() {
        let record = environment_record("env-vps", "Hetzner [VPS]");
        assert_eq!(record["kind"], "environment");
        assert_eq!(record["label"], "Hetzner VPS");
        let (context_id, kind, label) = record_reference(&record).unwrap();
        assert_eq!((kind.as_str(), label.as_str()), ("environment", "Hetzner VPS"));
        assert_eq!(context_id, kind_scoped_id("environment", "env-vps"));
    }
}
