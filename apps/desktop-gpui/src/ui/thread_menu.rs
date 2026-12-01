//! The sidebar thread menu: `buildThreadActionMenuItems` from
//! `apps/web/src/components/threadActionMenu.logic.ts`, shown the way the desktop app's
//! `ElectronMenu.showContextMenu` turns those items into an OS menu.

use crate::i18n::{number, t, t_ctx, t_with};
use crate::model::snooze::Preset;
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::native_menu::NativeMenu;
use gpui_kit::{Action, Menu, MenuItem};

/// What a thread menu item does, with what it needs once the menu has closed.
#[derive(Clone, Debug, PartialEq)]
pub enum Choice {
    NewThreadOnBranch,
    Pin,
    Unpin,
    Settle,
    Unsettle,
    Snooze(Preset),
    SnoozeCustom,
    Wake,
    Rename,
    RegenerateTitle,
    MarkUnread,
    FilterByProject,
    AutoSettle(bool),
    CopyPath,
    CopyBranch,
    CopyThread,
    CopyThreadId,
    ProjectSettings,
    Archive,
    Delete,
    /// An item of the menu for the sidebar's multi-selection.
    Bulk(Bulk),
}

/// `handleMultiSelectContextMenu`'s items.
#[derive(Clone, Debug, PartialEq)]
pub enum Bulk {
    Unpin,
    Settle,
    Snooze(Preset),
    SnoozeCustom,
    RegenerateTitles,
    MarkUnread,
    Delete,
}

/// What the selection's menu offers, counted over the selected threads.
#[derive(Clone, Debug, Default)]
pub struct BulkState {
    pub count: usize,
    pub pinned: usize,
    pub settling: usize,
    /// Every selected thread can be snoozed now.
    pub can_snooze: bool,
    /// Threads whose server regenerates titles, and those not already regenerating.
    pub titles_supported: usize,
    pub titles_actionable: usize,
    pub mark_unread: usize,
    pub snooze_presets: Vec<Preset>,
}

pub fn build_bulk_items(state: &BulkState) -> Vec<Item> {
    let bulk = |label: String, choice: Bulk| item(label, Choice::Bulk(choice));
    let count = |n: usize| number(n);
    let mut items = Vec::new();
    if state.pinned > 0 {
        items.push(bulk(t_with("Unpin ({count})", &[("count", &count(state.pinned))]), Bulk::Unpin));
    }
    items.push(Item {
        disabled: state.settling == 0,
        ..bulk(t_with("Settle ({count})", &[("count", &count(state.settling))]), Bulk::Settle)
    });
    if state.can_snooze {
        let mut children: Vec<Item> = state
            .snooze_presets
            .iter()
            .map(|preset| Item {
                detail: preset.detail.clone(),
                ..bulk(preset.label.clone(), Bulk::Snooze(preset.clone()))
            })
            .collect();
        children.push(Item {
            separator_before: !state.snooze_presets.is_empty(),
            ..bulk(t("Custom…"), Bulk::SnoozeCustom)
        });
        items.push(submenu(t_with("Snooze ({count})", &[("count", &count(state.count))]), children));
    }
    if state.titles_supported > 0 {
        items.push(if state.titles_actionable == 0 {
            Item {
                disabled: true,
                ..bulk(
                    t_with("Regenerating… ({count})", &[("count", &count(state.titles_supported))]),
                    Bulk::RegenerateTitles,
                )
            }
        } else {
            bulk(
                t_with("Regenerate titles ({count})", &[("count", &count(state.titles_actionable))]),
                Bulk::RegenerateTitles,
            )
        });
    }
    if state.mark_unread > 0 {
        items.push(bulk(
            t_with("Mark unread ({count})", &[("count", &count(state.mark_unread))]),
            Bulk::MarkUnread,
        ));
    }
    items.push(Item {
        destructive: true,
        ..bulk(t_with("Delete ({count})", &[("count", &count(state.count))]), Bulk::Delete)
    });
    items
}

/// The boring sidebar's project folder menu (`handleProjectFolderContextMenu`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProjectChoice {
    NewThread,
    CopyPath,
    Pin,
    Unpin,
    Settings,
}

#[derive(Clone, PartialEq, Action)]
#[action(namespace = t3, no_json)]
pub struct ProjectMenu {
    pub project_id: String,
    pub choice: ProjectChoice,
}

/// New thread, Copy path, Pin or Unpin project when the project can be pinned, and Project
/// settings.
pub fn project_menu(project_id: &str, pinned: Option<bool>) -> NativeMenu {
    let entry = |label: String, choice: ProjectChoice| {
        MenuItem::action(
            os_label(&label),
            ProjectMenu {
                project_id: project_id.to_owned(),
                choice,
            },
        )
    };
    let mut items = vec![
        entry(t("New thread"), ProjectChoice::NewThread),
        entry(t("Copy path"), ProjectChoice::CopyPath),
    ];
    match pinned {
        Some(true) => items.push(entry(t("Unpin project"), ProjectChoice::Unpin)),
        Some(false) => items.push(entry(t("Pin project"), ProjectChoice::Pin)),
        None => {}
    }
    items.push(entry(t("Project settings"), ProjectChoice::Settings));
    NativeMenu::from(Menu::new("").items(items))
}

/// Dispatched to the window's focus when an item is picked; the workspace hands it to the sidebar.
#[derive(Clone, PartialEq, Action)]
#[action(namespace = t3, no_json)]
pub struct ThreadMenu {
    pub thread_id: String,
    pub choice: Choice,
}

/// `ContextMenuItem`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Item {
    pub label: String,
    /// `None` for a submenu, which only opens its children.
    pub choice: Option<Choice>,
    pub detail: String,
    pub disabled: bool,
    pub checked: Option<bool>,
    pub destructive: bool,
    pub separator_before: bool,
    pub children: Vec<Item>,
}

fn item(label: impl Into<String>, choice: Choice) -> Item {
    Item {
        label: label.into(),
        choice: Some(choice),
        ..Item::default()
    }
}

fn submenu(label: impl Into<String>, children: Vec<Item>) -> Item {
    Item {
        label: label.into(),
        children,
        ..Item::default()
    }
}

/// Server support: each is off until the environment's config has loaded.
#[derive(Clone, Copy, Debug, Default)]
pub struct Supports {
    pub settlement: bool,
    pub auto_settle_opt_out: bool,
    pub snooze: bool,
    pub pinning: bool,
    pub title_regeneration: bool,
}

/// `ThreadActionMenuState`, less what this client has no surface for yet (find, guest links,
/// moving threads between machines, turning a folder into a project).
#[derive(Clone, Debug, Default)]
pub struct MenuState {
    pub branch: Option<String>,
    /// The thread's project name and whether the sidebar is filtered to it.
    pub project_filter: Option<(String, bool)>,
    pub pinned: bool,
    pub settled: bool,
    pub auto_settle_enabled: bool,
    pub snoozed: bool,
    pub can_snooze_now: bool,
    pub regenerating_title: bool,
    pub running: bool,
    pub can_mark_unread: bool,
    pub can_rename: bool,
    pub supports: Supports,
    pub snooze_presets: Vec<Preset>,
}

pub fn build_items(state: &MenuState) -> Vec<Item> {
    let mut items = Vec::new();
    if let Some(branch) = &state.branch {
        items.push(item(
            t_with("New thread on {branch}", &[("branch", branch)]),
            Choice::NewThreadOnBranch,
        ));
    }
    if state.supports.pinning {
        items.push(if state.pinned {
            item(t("Unpin thread"), Choice::Unpin)
        } else {
            item(t("Pin thread"), Choice::Pin)
        });
    }
    if state.supports.settlement {
        items.push(if state.settled {
            item(t("Un-settle thread"), Choice::Unsettle)
        } else {
            item(t("Settle thread"), Choice::Settle)
        });
    }
    if state.supports.snooze {
        if state.snoozed {
            items.push(item(t("Wake thread"), Choice::Wake));
        } else {
            let mut children: Vec<Item> = state
                .snooze_presets
                .iter()
                .map(|preset| Item {
                    detail: preset.detail.clone(),
                    ..item(preset.label.clone(), Choice::Snooze(preset.clone()))
                })
                .collect();
            children.push(Item {
                separator_before: !state.snooze_presets.is_empty(),
                ..item(t("Custom…"), Choice::SnoozeCustom)
            });
            items.push(Item {
                disabled: !state.can_snooze_now,
                ..submenu(t_ctx("Snooze", "verb, snooze the thread"), children)
            });
        }
    }
    items.push(Item {
        disabled: !state.can_rename,
        separator_before: true,
        ..item(t("Rename thread"), Choice::Rename)
    });
    if state.supports.title_regeneration {
        items.push(Item {
            disabled: state.regenerating_title,
            ..item(
                if state.regenerating_title {
                    t("Regenerating…")
                } else {
                    t("Regenerate title")
                },
                Choice::RegenerateTitle,
            )
        });
    }
    if state.can_mark_unread && !state.running {
        items.push(item(t("Mark unread"), Choice::MarkUnread));
    }
    if let Some((project, active)) = &state.project_filter {
        items.push(item(
            if *active {
                t("Show all projects")
            } else {
                t_with("Filter by {project}", &[("project", project)])
            },
            Choice::FilterByProject,
        ));
    }
    if state.supports.auto_settle_opt_out {
        items.push(submenu(
            t("Auto-settle behavior"),
            vec![
                Item {
                    checked: Some(state.auto_settle_enabled),
                    ..item(t("Follow settings"), Choice::AutoSettle(true))
                },
                Item {
                    checked: Some(!state.auto_settle_enabled),
                    ..item(t_ctx("Never", "auto-settle never"), Choice::AutoSettle(false))
                },
            ],
        ));
    }
    let mut copy = vec![item(t_ctx("Path", "copy the file path"), Choice::CopyPath)];
    if state.branch.is_some() {
        copy.push(item(t_ctx("Branch", "copy the git branch name"), Choice::CopyBranch));
    }
    copy.push(item(t_ctx("Thread", "copy the thread contents"), Choice::CopyThread));
    copy.push(item(t("Thread ID"), Choice::CopyThreadId));
    items.push(Item {
        separator_before: true,
        ..submenu(t_ctx("Copy", "submenu of things to copy"), copy)
    });
    items.push(item(t("Project settings"), Choice::ProjectSettings));
    items.push(Item {
        disabled: state.running,
        separator_before: true,
        ..item(t("Archive thread"), Choice::Archive)
    });
    items.push(Item {
        destructive: true,
        ..item(t_ctx("Delete", "verb, delete the thread"), Choice::Delete)

    });
    items
}

/// One row of the menu as the OS shows it.
#[derive(Clone, Debug, PartialEq)]
pub enum Entry {
    Separator,
    Item {
        label: String,
        choice: Choice,
        disabled: bool,
        checked: Option<bool>,
        destructive: bool,
    },
    Submenu {
        label: String,
        disabled: bool,
        entries: Vec<Entry>,
    },
}

/// `normalizeContextMenuItems` and `buildTemplate`: details join the label in parentheses,
/// separators never lead or double, and the first destructive item starts a section unless an
/// explicit separator already began one.
pub fn entries(items: &[Item]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    let mut destructive_separated = false;
    let mut explicit_section = false;
    let separate = |out: &mut Vec<Entry>| {
        if !out.is_empty() && out.last() != Some(&Entry::Separator) {
            out.push(Entry::Separator);
        }
    };
    for item in items {
        let label = if item.detail.is_empty() {
            item.label.clone()
        } else {
            format!("{} ({})", item.label, item.detail)
        };
        let entry = match &item.choice {
            Some(choice) => Entry::Item {
                label,
                choice: choice.clone(),
                disabled: item.disabled,
                checked: item.checked,
                destructive: item.destructive,
            },
            None => {
                let children = entries(&item.children);
                if children.is_empty() {
                    continue;
                }
                Entry::Submenu {
                    label,
                    disabled: item.disabled,
                    entries: children,
                }
            }
        };
        if item.separator_before {
            separate(&mut out);
            explicit_section = true;
        }
        if item.destructive && !destructive_separated && !explicit_section && !out.is_empty() {
            separate(&mut out);
            destructive_separated = true;
        }
        out.push(entry);
    }
    out
}

/// Win32 menus read a single `&` as a mnemonic marker and drop it.
fn os_label(label: &str) -> String {
    if cfg!(target_os = "windows") {
        label.replace('&', "&&")
    } else {
        label.to_owned()
    }
}

fn menu_items(entries: Vec<Entry>, thread_id: &str) -> Vec<MenuItem> {
    entries
        .into_iter()
        .map(|entry| match entry {
            Entry::Separator => MenuItem::separator(),
            Entry::Item {
                label,
                choice,
                disabled,
                checked,
                ..
            } => MenuItem::action(
                os_label(&label),
                ThreadMenu {
                    thread_id: thread_id.to_owned(),
                    choice,
                },
            )
            .checked(checked == Some(true))
            .disabled(disabled),
            Entry::Submenu {
                label,
                disabled,
                entries,
            } => MenuItem::submenu(
                Menu::new(os_label(&label))
                    .items(menu_items(entries, thread_id))
                    .disabled(disabled),
            ),
        })
        .collect()
}

/// The OS menu (a drawn one on Linux). On macOS a trailing destructive item carries the trash
/// symbol Electron gives it.
pub fn native_menu(mut entries: Vec<Entry>, thread_id: &str) -> NativeMenu {
    let destructive = match entries.last() {
        Some(Entry::Item {
            destructive: true, ..
        }) if cfg!(target_os = "macos") => entries.pop(),
        _ => None,
    };
    let menu = NativeMenu::from(Menu::new("").items(menu_items(entries, thread_id)));
    match destructive {
        Some(Entry::Item {
            label,
            choice,
            disabled,
            ..
        }) => menu.menu_with_icon_disabled(
            label,
            super::widgets::lucide(Lucide::Trash),
            disabled,
            Box::new(ThreadMenu {
                thread_id: thread_id.to_owned(),
                choice,
            }),
        ),
        _ => menu,
    }
}

#[cfg(test)]
mod tests {
    use super::{Choice, Entry, MenuState, Supports, build_items, entries};
    use crate::model::snooze::Preset;

    fn supported() -> Supports {
        Supports {
            settlement: true,
            auto_settle_opt_out: true,
            snooze: true,
            pinning: true,
            title_regeneration: true,
        }
    }

    fn state() -> MenuState {
        MenuState {
            branch: Some("master".into()),
            project_filter: Some(("replay-project".into(), false)),
            auto_settle_enabled: true,
            can_snooze_now: true,
            can_mark_unread: true,
            can_rename: true,
            supports: supported(),
            snooze_presets: vec![Preset {
                label: "In 1 hour".into(),
                detail: "9:18 AM".into(),
                until: "2026-11-30T09:18:00.000Z".into(),
                after_minutes: Some(60),
            }],
            ..MenuState::default()
        }
    }

    fn labels(entries: &[Entry]) -> Vec<String> {
        entries
            .iter()
            .map(|entry| match entry {
                Entry::Separator => "---".to_owned(),
                Entry::Item { label, .. } => label.clone(),
                Entry::Submenu { label, .. } => format!("{label} >"),
            })
            .collect()
    }

    fn submenu<'a>(entries: &'a [Entry], name: &str) -> &'a [Entry] {
        entries
            .iter()
            .find_map(|entry| match entry {
                Entry::Submenu { label, entries, .. } if label == name => Some(entries.as_slice()),
                _ => None,
            })
            .unwrap()
    }

    #[test]
    fn matches_the_electron_menu() {
        let entries = entries(&build_items(&state()));
        assert_eq!(
            labels(&entries),
            [
                "New thread on master",
                "Pin thread",
                "Settle thread",
                "Snooze >",
                "---",
                "Rename thread",
                "Regenerate title",
                "Mark unread",
                "Filter by replay-project",
                "Auto-settle behavior >",
                "---",
                "Copy >",
                "Project settings",
                "---",
                "Archive thread",
                "Delete",
            ]
        );
        assert_eq!(
            labels(submenu(&entries, "Snooze")),
            ["In 1 hour (9:18 AM)", "---", "Custom…"]
        );
        assert_eq!(
            labels(submenu(&entries, "Copy")),
            ["Path", "Branch", "Thread", "Thread ID"]
        );
        let checks: Vec<Option<bool>> = submenu(&entries, "Auto-settle behavior")
            .iter()
            .map(|entry| match entry {
                Entry::Item { checked, .. } => *checked,
                _ => None,
            })
            .collect();
        assert_eq!(checks, [Some(true), Some(false)]);
    }

    #[test]
    fn follows_the_thread_state() {
        let mut state = state();
        state.branch = None;
        state.pinned = true;
        state.settled = true;
        state.snoozed = true;
        state.regenerating_title = true;
        state.running = true;
        state.project_filter = Some(("replay-project".into(), true));
        state.supports.auto_settle_opt_out = false;
        let entries = entries(&build_items(&state));
        assert_eq!(
            labels(&entries),
            [
                "Unpin thread",
                "Un-settle thread",
                "Wake thread",
                "---",
                "Rename thread",
                "Regenerating…",
                "Show all projects",
                "---",
                "Copy >",
                "Project settings",
                "---",
                "Archive thread",
                "Delete",
            ]
        );
        let disabled: Vec<&str> = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Item {
                    label,
                    disabled: true,
                    ..
                } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(disabled, ["Regenerating…", "Archive thread"]);
        assert_eq!(
            labels(submenu(&entries, "Copy")),
            ["Path", "Thread", "Thread ID"]
        );
    }

    #[test]
    fn snooze_stays_visible_but_disabled_while_it_would_wake() {
        let mut state = state();
        state.can_snooze_now = false;
        let entries = entries(&build_items(&state));
        assert!(entries.iter().any(|entry| matches!(
            entry,
            Entry::Submenu { label, disabled: true, .. } if label == "Snooze"
        )));
    }

    #[test]
    fn unloaded_config_leaves_the_local_actions() {
        let state = MenuState {
            can_rename: true,
            ..MenuState::default()
        };
        let entries = entries(&build_items(&state));
        assert_eq!(
            labels(&entries),
            [
                "Rename thread",
                "---",
                "Copy >",
                "Project settings",
                "---",
                "Archive thread",
                "Delete",
            ]
        );
        assert!(matches!(
            entries.last(),
            Some(Entry::Item {
                choice: Choice::Delete,
                destructive: true,
                ..
            })
        ));
    }

    #[test]
    fn bulk_menu_counts_the_selection() {
        use super::{BulkState, build_bulk_items};
        let state = BulkState {
            count: 3,
            pinned: 1,
            settling: 2,
            can_snooze: true,
            titles_supported: 3,
            titles_actionable: 3,
            mark_unread: 0,
            snooze_presets: state().snooze_presets,
        };
        let menu = entries(&build_bulk_items(&state));
        assert_eq!(
            labels(&menu),
            [
                "Unpin (1)",
                "Settle (2)",
                "Snooze (3) >",
                "Regenerate titles (3)",
                "---",
                "Delete (3)",
            ]
        );
        assert_eq!(
            labels(submenu(&menu, "Snooze (3)")),
            ["In 1 hour (9:18 AM)", "---", "Custom…"]
        );
        let busy = BulkState {
            settling: 0,
            can_snooze: false,
            titles_actionable: 0,
            ..state
        };
        let entries = entries(&build_bulk_items(&busy));
        assert_eq!(
            labels(&entries),
            ["Unpin (1)", "Settle (0)", "Regenerating… (3)", "---", "Delete (3)"]
        );
        let disabled: Vec<&str> = entries
            .iter()
            .filter_map(|entry| match entry {
                Entry::Item { label, disabled: true, .. } => Some(label.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(disabled, ["Settle (0)", "Regenerating… (3)"]);
    }

    #[test]
    fn destructive_items_open_a_section_once() {
        use super::Item;
        let plain = |label: &str| Item {
            label: label.into(),
            choice: Some(Choice::Rename),
            ..Item::default()
        };
        let destructive = |label: &str| Item {
            destructive: true,
            ..plain(label)
        };
        let entries = entries(&[plain("a"), destructive("b"), destructive("c")]);
        assert_eq!(labels(&entries), ["a", "---", "b", "c"]);
    }
}
