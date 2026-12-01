//! The slices of `packages/contracts` the native client reads. Unknown fields are ignored so
//! newer servers keep decoding.

pub mod activity;
pub mod browser;
pub mod change_request;
pub mod config;
pub mod device;
pub mod diff;
pub mod file_preview;
pub mod history;
pub mod host_pressure;
pub mod issue_detail;
pub mod issues;
pub mod keybinding_rows;
pub mod keybindings;
pub mod line_comments;
pub mod page_prefs;
pub mod palette;
pub mod palette_search;
pub mod plan;
pub mod pr_review;
pub mod pull_requests;
pub mod prompt;
pub mod requests;
pub mod rewind;
pub mod row_layout;
pub mod right_panel;
pub mod shell;
pub mod snooze;
pub mod subagent_workflow;
pub mod terminal;
pub mod thread;
pub mod thread_find;
pub mod timeline;
pub mod tool_diff;
pub mod toast;
pub mod usage;
pub mod usage_limits;
pub mod vcs;
pub mod welcome;
pub mod workflows;

pub use shell::{RowStatus, Section, Shell, ThreadShell, relative_time};

use serde::Deserialize;
use serde_json::Value;

pub(crate) fn decode<T: for<'de> Deserialize<'de>>(value: Option<&Value>) -> Option<T> {
    serde_json::from_value(value?.clone()).ok()
}

pub(crate) fn decode_list<T: for<'de> Deserialize<'de>>(value: Option<&Value>) -> Vec<T> {
    value
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|v| serde_json::from_value(v.clone()).ok())
                .collect()
        })
        .unwrap_or_default()
}

pub(crate) fn upsert<T>(items: &mut Vec<T>, item: T, id: impl Fn(&T) -> &String) {
    match items.iter().position(|existing| id(existing) == id(&item)) {
        Some(index) => items[index] = item,
        None => items.push(item),
    }
}

pub(crate) fn str_field<'a>(value: &'a Value, key: &str) -> Option<&'a str> {
    value.get(key).and_then(Value::as_str)
}

pub(crate) fn timestamp_ms(value: Option<&str>) -> Option<i64> {
    chrono::DateTime::parse_from_rfc3339(value?)
        .ok()
        .map(|d| d.timestamp_millis())
}
