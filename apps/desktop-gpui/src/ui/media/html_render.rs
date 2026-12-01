//! A page an agent rendered with `html_render` (`chat/HtmlRenderFrame.tsx`). The web shows the
//! page in an iframe. A platform web view cannot sit inside the virtualized timeline (it draws
//! over whatever scrolls past it), so this client shows the page's HTML at the frame's height,
//! and "Open full screen" opens the page in the Browser panel.

use super::store::{self, Source};
use crate::state::Stores;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::collections::HashMap;

/// `HTML_RENDER_MIN_HEIGHT`, `HTML_RENDER_MAX_HEIGHT` and `HTML_RENDER_COLUMN_WIDTH`.
const MIN_HEIGHT: f32 = 80.;
const MAX_HEIGHT: f32 = 2000.;
const COLUMN_WIDTH: f32 = 728.;

/// `HtmlRenderReference`.
#[derive(Clone, Debug, PartialEq)]
pub struct HtmlRender {
    pub attachment_id: String,
    pub title: String,
    pub height: f32,
    /// `(width, height)` measurements, by width.
    pub heights: Vec<(f32, f32)>,
}

fn clamp(height: f32) -> f32 {
    height.clamp(MIN_HEIGHT, MAX_HEIGHT)
}

/// `readHtmlRenderReference`.
fn read(value: &Value) -> Option<HtmlRender> {
    let attachment_id = value.get("attachmentId")?.as_str()?;
    if attachment_id.is_empty() || attachment_id.len() > 256 {
        return None;
    }
    let title = value.get("title")?.as_str()?.trim();
    let height = value.get("height")?.as_f64()? as f32;
    if !height.is_finite() {
        return None;
    }
    let mut heights: Vec<(f32, f32)> = value
        .get("heights")
        .and_then(Value::as_array)
        .map(|entries| {
            entries
                .iter()
                .filter_map(|entry| {
                    let pair = entry.as_array()?;
                    Some((pair.first()?.as_f64()? as f32, clamp(pair.get(1)?.as_f64()? as f32)))
                })
                .collect()
        })
        .unwrap_or_default();
    heights.sort_by(|a, b| a.0.total_cmp(&b.0));
    let title: String = title.chars().take(200).collect();
    Some(HtmlRender {
        attachment_id: attachment_id.to_owned(),
        title: if title.is_empty() { "HTML".into() } else { title },
        height: clamp(height),
        heights,
    })
}

/// The `htmlRender` a tool's structured result carries, wherever its envelope nests it.
fn find_reference(value: &Value, depth: usize) -> Option<HtmlRender> {
    if depth > 6 {
        return None;
    }
    match value {
        Value::String(text) if text.contains("htmlRender") => {
            serde_json::from_str::<Value>(text).ok().and_then(|v| find_reference(&v, depth + 1))
        }
        Value::Array(items) => items.iter().find_map(|v| find_reference(v, depth + 1)),
        Value::Object(map) => {
            if map.get("isError") == Some(&Value::Bool(true)) {
                return None;
            }
            if let Some(reference) = map.get("htmlRender").and_then(read) {
                return Some(reference);
            }
            ["structuredContent", "content", "text", "output", "data"]
                .iter()
                .filter_map(|key| map.get(*key))
                .find_map(|v| find_reference(v, depth + 1))
        }
        _ => None,
    }
}

/// `htmlRenderFromToolItem`: the page a completed `html_render` call published.
pub fn reference(item: &Value) -> Option<HtmlRender> {
    if item.get("type").and_then(Value::as_str) != Some("dynamic_tool")
        || item.get("status").and_then(Value::as_str) != Some("completed")
    {
        return None;
    }
    let tool = item.get("toolName").and_then(Value::as_str)?.to_ascii_lowercase();
    let named = tool == "execute"
        || tool.ends_with("__html_render")
        || tool.ends_with(".html_render")
        || tool.ends_with("/html_render")
        || tool.ends_with(":html_render")
        || tool == "html_render";
    if !named {
        return None;
    }
    find_reference(item.get("output")?, 0)
}

/// `htmlRenderFrameHeight` without a measured page: the taller measurement around `width`.
pub fn frame_height(reference: &HtmlRender, width: f32) -> f32 {
    let measured = |width: f32| -> Option<f32> {
        let heights = &reference.heights;
        let above = heights.iter().position(|(w, _)| *w >= width);
        let Some(above) = above else {
            return heights.last().map(|(_, h)| *h);
        };
        let low = if heights[above].0 == width {
            above
        } else {
            above.saturating_sub(1)
        };
        Some(heights[low].1.max(heights[above].1))
    };
    if reference.heights.is_empty() {
        return clamp(reference.height);
    }
    let cap = if measured(COLUMN_WIDTH).unwrap_or(0.) > reference.height {
        reference.height
    } else {
        MAX_HEIGHT
    };
    clamp(cap.min(measured(width).unwrap_or(reference.height)))
}

/// `htmlRenderFileName`.
fn file_name(title: &str) -> String {
    let mut name = String::new();
    let mut space = false;
    for c in title.chars() {
        let bad = matches!(c, '\\' | '/' | ':' | '*' | '?' | '"' | '<' | '>' | '|') || c.is_control();
        if bad || c.is_whitespace() {
            space = !name.is_empty();
            continue;
        }
        if space {
            name.push(' ');
            space = false;
        }
        name.push(c);
    }
    let name: String = name.chars().take(120).collect();
    let name = name.trim();
    format!("{}.html", if name.is_empty() { "Page" } else { name })
}

fn resource(reference: &HtmlRender) -> Value {
    json!({
        "_tag": "attachment",
        "attachmentId": reference.attachment_id,
        "fileName": file_name(&reference.title),
        "mimeType": "text/html",
        "disposition": "inline",
    })
}

enum Page {
    Loading,
    Ready(String),
    Failed,
}

#[derive(Default)]
struct Pages(HashMap<String, Page>);

impl Global for Pages {}

/// The page's HTML, fetched once per attachment.
fn page(reference: &HtmlRender, window: &mut Window, cx: &mut App) -> Option<Result<String, ()>> {
    if !cx.has_global::<Pages>() {
        cx.set_global(Pages::default());
    }
    match cx.global::<Pages>().0.get(&reference.attachment_id) {
        Some(Page::Ready(html)) => return Some(Ok(html.clone())),
        Some(Page::Failed) => return Some(Err(())),
        Some(Page::Loading) => return None,
        None => {}
    }
    cx.global_mut::<Pages>()
        .0
        .insert(reference.attachment_id.clone(), Page::Loading);
    let client = Stores::get(cx).client.clone();
    let source = Source::asset(resource(reference));
    let id = reference.attachment_id.clone();
    let view = window.current_view();
    let (done, result) = async_channel::bounded::<Option<String>>(1);
    std::thread::spawn(move || {
        let html = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .ok()
            .and_then(|runtime| {
                runtime.block_on(async {
                    let url = store::open_url(&source, &client).await?;
                    let response = reqwest::get(&url).await.ok()?;
                    if !response.status().is_success() {
                        return None;
                    }
                    response.text().await.ok()
                })
            });
        let _ = done.send_blocking(html);
    });
    window
        .spawn(cx, async move |cx| {
            let html = result.recv().await.ok().flatten();
            let _ = cx.update(|_, cx| {
                cx.global_mut::<Pages>().0.insert(
                    id,
                    match html {
                        Some(html) => Page::Ready(html),
                        None => Page::Failed,
                    },
                );
                cx.notify(view);
            });
        })
        .detach();
    None
}

/// `Button variant="glass" size="icon-xs"`.
fn glass_button(id: impl Into<ElementId>, icon: Lucide, cx: &App) -> Stateful<Div> {
    let theme = cx.theme();
    let border = theme.border;
    div()
        .id(id.into())
        .size(px(24.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border_1()
        .border_color(theme.border.opacity(0.6))
        .map(|d| crate::ui::popup::dialog_glass(d, cx))
        .cursor_pointer()
        .hover(move |s| s.border_color(border))
        .child(lucide(icon).size(px(14.)).text_color(theme.muted_foreground))
}

/// `HtmlRenderFrame`, `width` wide.
pub fn frame(
    item_id: &str,
    reference: &HtmlRender,
    thread_id: Option<&str>,
    width: Pixels,
    window: &mut Window,
    cx: &mut App,
) -> AnyElement {
    let height = frame_height(reference, f32::from(width));
    let theme = cx.theme().clone();
    let body: AnyElement = match page(reference, window, cx) {
        None => div().into_any_element(),
        Some(Err(())) => div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .tw_xs()
            .text_color(theme.muted_foreground)
            .child(crate::i18n::t_text("Unable to load {1}", &[&reference.title], None))
            .into_any_element(),
        Some(Ok(html)) => {
            let fence = if html.contains("```") { "````" } else { "```" };
            div()
                .id(SharedString::from(format!("html-render-{item_id}")))
                .size_full()
                .overflow_y_scroll()
                .child(crate::ui::markdown::markdown(
                    format!("html-render-{item_id}"),
                    &format!("{fence}html\n{}\n{fence}", html.trim_end()),
                ))
                .into_any_element()
        }
    };
    let open = {
        let source = Source::asset(resource(reference));
        let thread = thread_id.map(str::to_owned);
        let client = Stores::get(cx).client.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            let source = source.clone();
            let client = client.clone();
            let thread = thread.clone();
            window
                .spawn(cx, async move |cx| {
                    let url = store::open_url(&source, &client).await;
                    let _ = cx.update(|_, cx| match (url, thread) {
                        (Some(url), Some(thread)) => {
                            let browser = crate::ui::right_panel::browser::store(cx);
                            browser.update(cx, |browser, cx| browser.open_tab(&thread, Some(url), None, cx));
                        }
                        _ => {
                            let stores = Stores::get(cx);
                            stores.show_toast(
                                crate::state::Toast::error(crate::i18n::t("Page unavailable"))
                                    .description(crate::i18n::t("Reconnect to the environment and try again.")),
                                cx,
                            );
                        }
                    });
                })
                .detach();
        }
    };
    div()
        .relative()
        .w_full()
        .h(px(height))
        .child(body)
        .child(
            div().absolute().top_2().right_2().child(
                glass_button(
                    SharedString::from(format!("html-render-open-{item_id}")),
                    Lucide::Maximize2,
                    cx,
                )
                .tooltip(tip(crate::i18n::t_jsx("Open full screen")))
                .on_click(open),
            ),
        )
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{HtmlRender, file_name, frame_height, reference};
    use serde_json::json;

    #[test]
    fn a_completed_html_render_call_carries_its_page() {
        let item = json!({
            "type": "dynamic_tool",
            "status": "completed",
            "toolName": "mcp__t3-code__html_render",
            "output": {"content": [{"type": "text", "text": "{\"htmlRender\":{\"attachmentId\":\"att_1\",\"title\":\" Report \",\"height\":5000,\"heights\":[[640,300],[320,900]]}}"}]},
        });
        let found = reference(&item).unwrap();
        assert_eq!(found.attachment_id, "att_1");
        assert_eq!(found.title, "Report");
        assert_eq!(found.height, 2000.);
        assert_eq!(found.heights, vec![(320., 900.), (640., 300.)]);
        let mut failed = item.clone();
        failed["status"] = json!("failed");
        assert!(reference(&failed).is_none());
    }

    #[test]
    fn frames_take_the_taller_neighbouring_measurement() {
        let page = HtmlRender {
            attachment_id: "a".into(),
            title: "T".into(),
            height: 500.,
            heights: vec![(320., 900.), (728., 400.), (1000., 350.)],
        };
        assert_eq!(frame_height(&page, 728.), 400.);
        assert_eq!(frame_height(&page, 500.), 900.);
        assert_eq!(frame_height(&page, 2000.), 350.);
        assert_eq!(file_name("a/b: c"), "a b c.html");
        assert_eq!(file_name("  "), "Page.html");
    }
}
