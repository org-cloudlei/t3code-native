//! What the branch pickers and git actions share across views: listed refs per checkout
//! (`usePaginatedBranches`), a just-switched branch held until the status catches up
//! (`BranchHold`), and each checkout's running source control action (`vcsActionManager`).

use crate::model::vcs::{ActionState, REF_PAGE_LIMIT, RefPage, Success, SUCCESS_VISIBLE_MS};
use crate::state::Stores;
use gpui_kit::*;
use serde_json::json;
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Clone, Debug, Default)]
pub struct RefList {
    pub query: String,
    pub page: Option<RefPage>,
    pub loading: bool,
    pub fetching_next: bool,
    pub error: Option<String>,
    generation: u64,
}

/// `BranchHold`: a finished checkout's branch shows until the status reports any change,
/// because the status stream and the RPC reply are not ordered.
#[derive(Clone, Debug, PartialEq)]
pub struct Hold {
    pub branch: String,
    /// The branch the status showed before the switch.
    pub replaces: Option<String>,
}

pub struct GitStore {
    refs: HashMap<String, RefList>,
    holds: HashMap<String, Hold>,
    /// Checkouts with a branch switch or create in flight, and the branch shown meanwhile.
    switching: HashMap<String, Option<String>>,
    actions: HashMap<String, ActionState>,
    successes: HashMap<String, (Success, u64)>,
    initializing: HashSet<String>,
    epoch: Instant,
}

struct Global(Entity<GitStore>);

impl gpui_kit::Global for Global {}

pub fn init(cx: &mut App) {
    if !cx.has_global::<Global>() {
        let store = cx.new(|_| GitStore {
            refs: HashMap::new(),
            holds: HashMap::new(),
            switching: HashMap::new(),
            actions: HashMap::new(),
            successes: HashMap::new(),
            initializing: HashSet::new(),
            epoch: Instant::now(),
        });
        cx.set_global(Global(store));
    }
}

pub fn entity(cx: &App) -> Option<Entity<GitStore>> {
    cx.try_global::<Global>().map(|g| g.0.clone())
}

impl GitStore {
    pub fn now_ms(&self) -> u64 {
        self.epoch.elapsed().as_millis() as u64
    }

    pub fn refs(&self, cwd: &str) -> Option<&RefList> {
        self.refs.get(cwd)
    }

    /// The branch a checkout shows now: a switch in flight, else a hold the status has not yet
    /// replaced.
    pub fn shown_branch(&self, cwd: &str, status_branch: Option<&str>) -> Option<Option<String>> {
        if let Some(pending) = self.switching.get(cwd) {
            return Some(pending.clone());
        }
        self.holds
            .get(cwd)
            .filter(|hold| hold.replaces.as_deref() == status_branch)
            .map(|hold| Some(hold.branch.clone()))
    }

    pub fn switching(&self, cwd: &str) -> bool {
        self.switching.contains_key(cwd)
    }

    pub fn action(&self, cwd: &str) -> Option<&ActionState> {
        self.actions.get(cwd)
    }

    /// The inline success while it is still due to show.
    pub fn success(&self, cwd: &str) -> Option<&Success> {
        let now = self.now_ms();
        self.successes
            .get(cwd)
            .filter(|(_, expires)| *expires > now)
            .map(|(success, _)| success)
    }

    pub fn initializing(&self, cwd: &str) -> bool {
        self.initializing.contains(cwd)
    }
}

/// Starts (or restarts) the checkout's first page of refs for `query`.
pub fn load_refs(stores: &Stores, cwd: &str, query: &str, cx: &mut App) {
    let Some(store) = entity(cx) else { return };
    let query = crate::model::vcs::sanitize_new_ref_name(query);
    let generation = store.update(cx, |store, cx| {
        let list = store.refs.entry(cwd.to_owned()).or_default();
        list.generation += 1;
        list.query = query.clone();
        list.loading = true;
        list.fetching_next = false;
        list.error = None;
        cx.notify();
        list.generation
    });
    let mut input = json!({"cwd": cwd, "limit": REF_PAGE_LIMIT});
    if !query.is_empty() {
        input["query"] = json!(query);
    }
    fetch(stores, store, cwd.to_owned(), generation, input, false, cx);
}

/// `loadNext`: the page after the last one listed.
pub fn load_next(stores: &Stores, cwd: &str, cx: &mut App) {
    let Some(store) = entity(cx) else { return };
    let Some((cursor, query, generation)) = store.update(cx, |store, cx| {
        let list = store.refs.get_mut(cwd)?;
        let cursor = list.page.as_ref()?.next_cursor?;
        if list.loading || list.fetching_next {
            return None;
        }
        list.fetching_next = true;
        cx.notify();
        Some((cursor, list.query.clone(), list.generation))
    }) else {
        return;
    };
    let mut input = json!({"cwd": cwd, "limit": REF_PAGE_LIMIT, "cursor": cursor});
    if !query.is_empty() {
        input["query"] = json!(query);
    }
    fetch(stores, store, cwd.to_owned(), generation, input, true, cx);
}

fn fetch(
    stores: &Stores,
    store: Entity<GitStore>,
    cwd: String,
    generation: u64,
    input: serde_json::Value,
    append: bool,
    cx: &mut App,
) {
    let reply = stores.client.call_with_reply("vcs.listRefs", input);
    cx.spawn(async move |cx| {
        let result = reply.recv().await;
        store.update(cx, |store, cx| {
            let Some(list) = store.refs.get_mut(&cwd).filter(|l| l.generation == generation) else {
                return;
            };
            list.loading = false;
            list.fetching_next = false;
            match result {
                Ok(Ok(value)) => {
                    let page = RefPage::parse(&value);
                    match (&mut list.page, append) {
                        (Some(existing), true) => existing.extend(page),
                        _ => list.page = Some(page),
                    }
                }
                Ok(Err(error)) => {
                    list.error = Some(crate::model::vcs::error_message(&error));
                }
                Err(_) => list.error = Some(crate::i18n::t("Failed to load refs.")),
            }
            cx.notify();
        });
    })
    .detach();
}

/// `refreshLocalStatusForPicker`: picks up checkouts made outside the app.
pub fn refresh_local_status(stores: &Stores, cwd: &str) {
    stores
        .client
        .call("vcs.refreshStatus", json!({"cwd": cwd, "localOnly": true}));
}

pub fn set_switching(cwd: &str, branch: Option<Option<String>>, cx: &mut App) {
    let Some(store) = entity(cx) else { return };
    store.update(cx, |store, cx| {
        match branch {
            Some(branch) => store.switching.insert(cwd.to_owned(), branch),
            None => store.switching.remove(cwd),
        };
        cx.notify();
    });
}

pub fn set_hold(cwd: &str, hold: Option<Hold>, cx: &mut App) {
    let Some(store) = entity(cx) else { return };
    store.update(cx, |store, cx| {
        match hold {
            Some(hold) => store.holds.insert(cwd.to_owned(), hold),
            None => store.holds.remove(cwd),
        };
        cx.notify();
    });
}

/// Drops holds the status has moved past.
pub fn settle_hold(cwd: &str, status_branch: Option<&str>, cx: &mut App) {
    let Some(store) = entity(cx) else { return };
    let stale = store
        .read(cx)
        .holds
        .get(cwd)
        .is_some_and(|hold| hold.replaces.as_deref() != status_branch);
    if stale {
        set_hold(cwd, None, cx);
    }
}

pub fn set_action(cwd: &str, state: Option<ActionState>, cx: &mut App) {
    let Some(store) = entity(cx) else { return };
    store.update(cx, |store, cx| {
        match state {
            Some(state) => store.actions.insert(cwd.to_owned(), state),
            None => store.actions.remove(cwd),
        };
        cx.notify();
    });
}

pub fn update_action(cwd: &str, f: impl FnOnce(&mut ActionState, u64), cx: &mut App) {
    let Some(store) = entity(cx) else { return };
    store.update(cx, |store, cx| {
        let now = store.now_ms();
        if let Some(state) = store.actions.get_mut(cwd) {
            f(state, now);
            cx.notify();
        }
    });
}

/// Shows `success` in place of the quick action for 10s (`InlineGitActionSuccess`).
pub fn show_success(cwd: &str, success: Option<Success>, cx: &mut App) {
    let Some(store) = entity(cx) else { return };
    store.update(cx, |store, cx| {
        match success {
            Some(success) => {
                let expires = store.now_ms() + SUCCESS_VISIBLE_MS;
                store.successes.insert(cwd.to_owned(), (success, expires));
            }
            None => {
                store.successes.remove(cwd);
            }
        }
        cx.notify();
    });
    let cwd = cwd.to_owned();
    cx.spawn(async move |cx| {
        cx.background_executor()
            .timer(Duration::from_millis(SUCCESS_VISIBLE_MS + 50))
            .await;
        store.update(cx, |store, cx| {
            let now = store.now_ms();
            if store.successes.get(&cwd).is_some_and(|(_, expires)| *expires <= now) {
                store.successes.remove(&cwd);
                cx.notify();
            }
        });
    })
    .detach();
}

pub fn set_initializing(cwd: &str, on: bool, cx: &mut App) {
    let Some(store) = entity(cx) else { return };
    store.update(cx, |store, cx| {
        if on {
            store.initializing.insert(cwd.to_owned());
        } else {
            store.initializing.remove(cwd);
        }
        cx.notify();
    });
}
