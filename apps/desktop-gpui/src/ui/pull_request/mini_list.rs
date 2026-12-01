//! `ThreadPullRequestsMiniList` as the thread hover card's footer shows it: the thread's pull
//! requests in their stacks, eight at most, each as its state glyph, number and title.

use crate::i18n::{t_jsx_ctx, t_text};
use crate::model::ThreadShell;
use crate::model::change_request::state_key;
use crate::ui::right_panel::linked_items::{self, Line};
use crate::ui::widgets::{Typography, lucide};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::Value;

/// `LINKED_ITEMS_PREVIEW_LIMIT`.
const LIMIT: usize = 8;

/// The lines the list shows and how many it leaves for "+N more".
pub fn lines(thread: &ThreadShell) -> (Vec<Line>, usize) {
    let mut lines = linked_items::lines(&linked_items::visible(thread));
    let hidden = lines.len().saturating_sub(LIMIT);
    lines.truncate(LIMIT);
    (lines, hidden)
}

/// The list, or `None` when the thread has no pull requests to show.
pub fn render(thread: &ThreadShell, cx: &App) -> Option<Div> {
    let (lines, hidden) = lines(thread);
    if lines.is_empty() {
        return None;
    }
    let theme = cx.theme();
    let rows = lines.iter().map(|line| {
        let snapshot = line.link.get("snapshot").filter(|s| s.is_object());
        let text = |value: &Value, key: &str| value.get(key).and_then(Value::as_str).map(str::to_owned);
        let (icon, tone) = match snapshot {
            Some(snapshot) => {
                let key = state_key(
                    snapshot.get("state").and_then(Value::as_str).unwrap_or_default(),
                    snapshot.get("isDraft").and_then(Value::as_bool) == Some(true),
                );
                super::parts::state_glyph(key, cx)
            }
            None => (lucide(Lucide::GitPullRequestArrow), theme.muted_foreground),
        };
        let title = snapshot
            .and_then(|s| text(s, "title"))
            .or_else(|| text(&line.link, "repository"))
            .unwrap_or_default();
        let number = line.link.get("number").and_then(Value::as_u64).unwrap_or_default();
        let stack = line.stack.map(|(native, size)| {
            let kind = if native {
                t_jsx_ctx("stack", "a native stack of pull requests")
            } else {
                t_jsx_ctx("chain", "a chain of pull requests based on each other")
            };
            div()
                .ml_auto()
                .flex_none()
                .pl_1()
                .tw(10., 14.)
                .child(format!("{kind} · {size}"))
        });
        h_flex()
            .min_w_0()
            .pl(px(line.depth.min(3) as f32 * 12.))
            .gap_2()
            .child(icon.size(px(12.)).flex_none().text_color(tone))
            .child(
                div()
                    .flex_none()
                    .font_family(theme.mono_font_family.clone())
                    .child(format!("#{number}")),
            )
            .child(div().min_w_0().truncate().text_color(theme.foreground.opacity(0.75)).child(title))
            .children(stack)
    });
    Some(
        v_flex()
            .child(v_flex().gap_1().children(rows))
            .when(hidden > 0, |d| {
                d.child(
                    div()
                        .px_1()
                        .pt_1()
                        .text_color(theme.muted_foreground)
                        .child(t_text("+{1} more", &[&hidden.to_string()], None)),
                )
            }),
    )
}

#[cfg(test)]
mod tests {
    use super::lines;
    use crate::model::ThreadShell;
    use serde_json::json;

    #[test]
    fn the_card_lists_eight_and_counts_the_rest() {
        let links: Vec<_> = (1..=10)
            .map(|n| {
                json!({
                    "host": "github.com", "repository": "acme/app", "number": n,
                    "url": format!("https://github.com/acme/app/pull/{n}"),
                    "source": "agent", "linkedAt": format!("2026-11-{n:02}T00:00:00.000Z"),
                    "snapshot": {"title": format!("PR {n}"), "state": "open", "isDraft": false,
                        "headBranch": format!("b{n}"), "baseBranch": "main",
                        "updatedAt": format!("2026-11-{n:02}T00:00:00.000Z")}
                })
            })
            .chain([json!({"host": "github.com", "repository": "acme/app", "number": 99,
                "source": "stack-dismissed", "url": "https://github.com/acme/app/pull/99"})])
            .collect();
        let thread: ThreadShell = serde_json::from_value(json!({
            "id": "t", "projectId": "p", "title": "T", "status": "idle", "pullRequests": links
        }))
        .unwrap();
        let (shown, hidden) = lines(&thread);
        assert_eq!(shown.len(), 8);
        assert_eq!(hidden, 2);
        assert!(shown.iter().all(|line| line.link["number"] != 99));
    }
}
