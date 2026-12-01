//! Servers: `chat/ThreadServersPanel.tsx`. Local servers the thread's terminals and agent
//! started (`useThreadDiscoveredPorts`), hidden while none run. A row opens the server in the
//! browser panel, or in the system browser with a modified or middle click.

use crate::i18n::{t, t_ctx};
use super::blocks::{HEADING, SECTION_PADDING, Size, heading, section};
use super::{ROW, fill, icon};
use crate::state::Stores;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};

/// The stream the block keeps while it shows (`previewEnvironment.discoveredServers({})`).
pub const STREAM: &str = "details-servers";
/// `SERVER_PAGE_COUNT`.
pub const PAGE: usize = 4;
/// A two-line row: `py-1.5` and the 1px border around a 16px name and a 16px detail line.
const SERVER_ROW: f32 = 2. + 12. + 16. + 2. + 16.;

/// `DiscoveredLocalServer`.
#[derive(Clone, Debug, PartialEq)]
pub struct Server {
    pub port: u16,
    pub url: String,
    pub process_name: Option<String>,
    pub pid: Option<u64>,
    /// Started in one of the thread's terminals, else by its agent.
    pub terminal: bool,
}

impl Server {
    fn key(&self) -> String {
        format!(
            "{}:{}",
            self.pid.map(|p| p.to_string()).unwrap_or_default(),
            self.port
        )
    }

    /// The detail line: who started it, then its process.
    pub fn detail(&self) -> String {
        let who = if self.terminal {
            t_ctx("Terminal", "who started a dev server")
        } else {
            t_ctx("Agent", "who started a dev server")
        };
        match &self.process_name {
            Some(name) => format!("{who} · {name}"),
            None => who,
        }
    }
}

/// The servers the thread's terminals or agent started.
pub fn for_thread(list: Option<&Value>, thread_id: &str) -> Vec<Server> {
    list.and_then(|l| l.get("servers"))
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|server| {
            let owner = |key: &str| {
                server
                    .pointer(&format!("/{key}/threadId"))
                    .and_then(Value::as_str)
            };
            let terminal = owner("terminal") == Some(thread_id);
            if !terminal && owner("agent") != Some(thread_id) {
                return None;
            }
            Some(Server {
                port: u16::try_from(server.get("port")?.as_u64()?).ok()?,
                url: server.get("url")?.as_str()?.to_owned(),
                process_name: server
                    .get("processName")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
                pid: server.get("pid").and_then(Value::as_u64),
                terminal,
            })
        })
        .collect()
}

/// The list's paging and the stop in flight, for the thread the card shows (the web keys the
/// list by thread).
#[derive(Default)]
pub struct State {
    thread: Option<String>,
    pub visible: Option<usize>,
    pub stopping: Option<String>,
}

impl State {
    pub fn follow(&mut self, thread: Option<&str>) {
        if self.thread.as_deref() != thread {
            *self = Self {
                thread: thread.map(str::to_owned),
                ..Self::default()
            };
        }
    }

    pub fn visible(&self) -> usize {
        self.visible.unwrap_or(PAGE)
    }
}

/// The heading over the first page; later pages scroll as the web's overflow rows do.
pub fn size(count: usize, visible: usize) -> Size {
    if count == 0 {
        return Size::ZERO;
    }
    let shown = count.min(visible);
    let first = shown.min(PAGE);
    Size {
        fitting: SECTION_PADDING
            + HEADING
            + SERVER_ROW * first as f32
            + if count > PAGE { ROW } else { 0. },
        lists: SERVER_ROW * (shown - first) as f32,
    }
}

fn stop(
    stores: &Stores,
    server: &Server,
    update: impl Fn(&mut App, Option<String>) + 'static,
    cx: &mut App,
) {
    let Some(pid) = server.pid else { return };
    update(cx, Some(server.key()));
    let reply = stores.client.call_with_reply(
        "preview.stopLocalServer",
        json!({"pid": pid, "port": server.port}),
    );
    let stores = stores.clone();
    cx.spawn(async move |cx| {
        let result = reply.recv().await;
        cx.update(|cx| {
            update(cx, None);
            if let Ok(Err(error)) = result {
                stores.notify_error(format!("{}: {error}", t("Could not stop server")), cx);
            }
        })
    })
    .detach();
}

fn open(thread_id: &str, server: &Server, external: bool, cx: &mut App) {
    if external {
        cx.open_url(&server.url);
        return;
    }
    let store = crate::ui::right_panel::browser::store(cx);
    let (thread_id, url) = (thread_id.to_owned(), server.url.clone());
    store.update(cx, |store, cx| {
        store.open_tab(&thread_id, Some(url), None, cx)
    });
}

/// The block: a row per server up to the page, then "Show N more" / "Show less".
pub fn render(
    stores: &Stores,
    thread_id: &str,
    servers: &[Server],
    state: &State,
    can_stop: bool,
    update: impl Fn(&mut App, &dyn Fn(&mut State)) + Clone + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let fill = fill(cx);
    let visible = state.visible();
    let hidden = servers.len().saturating_sub(visible);
    let external = if cfg!(target_os = "macos") {
        "⌘-click"
    } else {
        "Ctrl-click"
    };
    let mut rows: Vec<AnyElement> = Vec::new();
    for server in servers.iter().take(visible) {
        let key = server.key();
        let stoppable = can_stop && server.pid.is_some();
        let group = SharedString::from(format!("details-server-{key}"));
        let open_server = {
            let (thread_id, server) = (thread_id.to_owned(), server.clone());
            move |event: &ClickEvent, _: &mut Window, cx: &mut App| {
                let modified = event.modifiers().platform || event.modifiers().control;
                open(&thread_id, &server, modified, cx)
            }
        };
        let middle = {
            let (thread_id, server) = (thread_id.to_owned(), server.clone());
            move |_: &MouseUpEvent, _: &mut Window, cx: &mut App| {
                open(&thread_id, &server, true, cx)
            }
        };
        let row = h_flex()
            .id(SharedString::from(format!("details-server-row-{key}")))
            .w_full()
            .min_h(px(ROW))
            .py(px(6.))
            .px(px(11.))
            .gap(px(10.))
            .rounded(px(8.))
            .border_1()
            .border_color(transparent_black())
            .cursor_pointer()
            .hover(move |s| s.bg(fill))
            .on_click(open_server)
            .on_mouse_up(MouseButton::Middle, middle)
            .tooltip(tip(crate::i18n::t_text(
                "Open in the browser panel. {1} for your browser.",
                &[external],
                None,
            )))
            .child(icon(Lucide::Globe, 16., cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(2.))
                    .when(stoppable, |d| d.pr_6())
                    .child(
                        div()
                            .truncate()
                            .tw(14., 16.)
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(theme.foreground.opacity(0.85))
                            .child(format!("localhost:{}", server.port)),
                    )
                    .child(
                        div()
                            .truncate()
                            .tw(11., 16.)
                            .text_color(theme.muted_foreground)
                            .child(server.detail()),
                    ),
            );
        let action = stoppable.then(|| {
            let busy = state.stopping.is_some();
            let spinning = state.stopping.as_deref() == Some(key.as_str());
            let destructive = theme.danger;
            let button = div()
                .id(SharedString::from(format!("details-server-stop-{key}")))
                .size_6()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .text_color(destructive)
                .tooltip(tip(crate::i18n::t_jsx("Stop server")))
                .child(if spinning {
                    super::spinner(12., cx)
                } else {
                    lucide(Lucide::Square).size_3().into_any_element()
                });
            let button = if busy {
                button.opacity(0.64)
            } else {
                let (stores, server, update) = (stores.clone(), server.clone(), update.clone());
                button
                    .cursor_pointer()
                    .hover(move |s| s.bg(fill))
                    .on_click(move |_, _, cx| {
                        cx.stop_propagation();
                        let update = update.clone();
                        stop(
                            &stores,
                            &server,
                            move |cx, key| update(cx, &|s: &mut State| s.stopping = key.clone()),
                            cx,
                        )
                    })
            };
            div()
                .absolute()
                .right(px(4.))
                .top_0()
                .bottom_0()
                .flex()
                .items_center()
                .opacity(0.)
                .group_hover(group.clone(), |s| s.opacity(1.))
                .child(button)
        });
        rows.push(
            div()
                .relative()
                .group(group)
                .child(row)
                .children(action)
                .into_any_element(),
        );
    }
    if servers.len() > PAGE {
        let muted = theme.muted_foreground;
        let hover = theme.foreground.opacity(0.8);
        let total = servers.len();
        rows.push(
            super::row("details-servers-more", cx)
                .text_color(muted)
                .cursor_pointer()
                .hover(move |s| s.bg(fill).text_color(hover))
                .on_click(move |_, _, cx| {
                    update(cx, &|s: &mut State| {
                        let visible = s.visible();
                        s.visible = Some(if visible < total {
                            visible + PAGE
                        } else {
                            PAGE
                        });
                    })
                })
                .child(
                    lucide(if hidden > 0 {
                        Lucide::ChevronDown
                    } else {
                        Lucide::ChevronUp
                    })
                    .size_4()
                    .flex_none(),
                )
                .child(if hidden > 0 {
                    crate::i18n::t_text("Show {1} more", &[&crate::i18n::number(hidden.min(PAGE))], None)
                } else {
                    crate::i18n::t_jsx("Show less")
                })
                .into_any_element(),
        );
    }
    section(vec![
        heading(t_ctx("Servers", "thread details section: running dev servers"), None, cx),
        v_flex().children(rows).into_any_element(),
    ])
    .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::{for_thread, size};
    use serde_json::json;

    #[test]
    fn the_threads_terminal_and_agent_servers() {
        let list = json!({"servers": [
            {"host": "localhost", "port": 5173, "url": "http://localhost:5173", "processName": "node",
             "pid": 10, "terminal": {"threadId": "t1", "terminalId": "x"}},
            {"host": "localhost", "port": 3000, "url": "http://localhost:3000", "processName": null,
             "pid": null, "terminal": null, "agent": {"threadId": "t1"}},
            {"host": "localhost", "port": 8080, "url": "http://localhost:8080", "processName": "go",
             "pid": 11, "terminal": {"threadId": "t2", "terminalId": "y"}},
        ], "scannedAt": ""});
        let servers = for_thread(Some(&list), "t1");
        assert_eq!(servers.len(), 2);
        assert_eq!(servers[0].detail(), "Terminal · node");
        assert_eq!(servers[1].detail(), "Agent");
        assert!(for_thread(None, "t1").is_empty());
    }

    #[test]
    fn later_pages_scroll_and_do_not_count_toward_density() {
        assert!(size(0, 4).is_empty());
        assert_eq!(size(1, 4).fitting, 18. + 36. + 48.);
        let six = size(6, 8);
        assert_eq!(six.fitting, 18. + 36. + 4. * 48. + 32.);
        assert_eq!(six.lists, 2. * 48.);
        assert_eq!(size(6, 4).lists, 0.);
    }
}
