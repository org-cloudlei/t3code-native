//! Thread search over every connected environment (`state/threadSearch.ts`'s
//! `createThreadSearchResultsAtomFamily`, `useConnectedThreadSearch`): each environment searches
//! its own threads, and the answers merge into one result.

use super::EnvId;
use crate::model::shell::ThreadShell;
use crate::state::Stores;
use gpui_kit::*;
use serde_json::{Value, json};

/// One environment's answer.
pub struct Answer {
    pub env: EnvId,
    pub result: Result<Value, String>,
}

/// The answers as one `OrchestrationV2SearchThreadsResult`: every match tagged with its
/// environment. Every environment failing is a failure; one failing beside another that answered
/// still counts as an answer.
pub fn merge(answers: &[Answer]) -> Result<Value, String> {
    let mut matches = Vec::new();
    let mut failures = Vec::new();
    for answer in answers {
        match &answer.result {
            Ok(value) => {
                for found in value.get("matches").and_then(Value::as_array).into_iter().flatten() {
                    let mut found = found.clone();
                    if let Some(object) = found.as_object_mut() {
                        object.insert("environmentId".into(), json!(answer.env.as_str()));
                    }
                    matches.push(found);
                }
            }
            Err(error) => failures.push(error.clone()),
        }
    }
    if !answers.is_empty() && failures.len() == answers.len() {
        return Err(failures.swap_remove(0));
    }
    Ok(json!({ "matches": matches }))
}

impl Stores {
    /// `orchestration.searchThreads` on every connected environment, with `input` as each one's
    /// query. Older settled rows an environment returns join that environment's shell.
    pub fn search_threads(&self, input: Value, cx: &App) -> async_channel::Receiver<Result<Value, String>> {
        let mut envs: Vec<EnvId> = self
            .environment_views(cx)
            .into_iter()
            .filter(|view| view.connected())
            .map(|view| view.id)
            .collect();
        if envs.is_empty() {
            envs.push(self.main_env(cx));
        }
        let replies: Vec<(EnvId, async_channel::Receiver<Result<Value, String>>)> = envs
            .into_iter()
            .map(|env| {
                let reply = self.client.on(&env).call_with_reply("orchestration.searchThreads", input.clone());
                (env, reply)
            })
            .collect();
        let (tx, rx) = async_channel::bounded(1);
        let stores = self.clone();
        cx.spawn(async move |cx| {
            let mut answers = Vec::new();
            for (env, reply) in replies {
                let result = reply.recv().await.unwrap_or_else(|_| Err("Not connected".into()));
                answers.push(Answer { env, result });
            }
            cx.update(|cx| stores.add_search_rows(&answers, cx));
            let _ = tx.send(merge(&answers)).await;
        })
        .detach();
        rx
    }

    /// Rows of older settled threads a search returned, each in its own environment's shell.
    fn add_search_rows(&self, answers: &[Answer], cx: &mut App) {
        for answer in answers {
            let Ok(value) = &answer.result else { continue };
            let Some(threads) = value.get("threads").and_then(Value::as_array) else {
                continue;
            };
            let rows: Vec<ThreadShell> = threads
                .iter()
                .filter_map(|t| serde_json::from_value(t.clone()).ok())
                .collect();
            if rows.is_empty() {
                continue;
            }
            let ids: Vec<String> = rows.iter().map(|t| t.id.clone()).collect();
            self.client.own(&answer.env, ids.clone());
            let env = answer.env.clone();
            self.shell.update(cx, |store, cx| {
                store.shell.add_older_settled(rows);
                for thread in store.shell.threads.iter_mut().filter(|t| ids.contains(&t.id)) {
                    thread.environment_id = env.clone();
                }
                cx.notify();
            });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{Answer, merge};
    use crate::environment::EnvId;
    use serde_json::json;

    #[test]
    fn matches_from_every_environment_merge_with_their_environment() {
        let answers = vec![
            Answer {
                env: EnvId::primary(),
                result: Ok(json!({"matches": [{"threadId": "a", "snippet": "x"}]})),
            },
            Answer {
                env: EnvId::new("env-box"),
                result: Ok(json!({"matches": [{"threadId": "b", "snippet": "y"}]})),
            },
            Answer {
                env: EnvId::new("env-off"),
                result: Err("Not connected".into()),
            },
        ];
        let merged = merge(&answers).unwrap();
        let matches = merged["matches"].as_array().unwrap();
        assert_eq!(matches.len(), 2);
        assert_eq!(matches[1]["environmentId"], "env-box");
        assert_eq!(matches[1]["threadId"], "b");
    }

    #[test]
    fn only_every_environment_failing_is_a_failure() {
        let failed = vec![Answer {
            env: EnvId::primary(),
            result: Err("down".into()),
        }];
        assert_eq!(merge(&failed).unwrap_err(), "down");
        assert_eq!(merge(&[]).unwrap()["matches"], json!([]));
    }
}
