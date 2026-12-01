//! Checks the Browser surface's web view embedding on its own: a GPUI window with a page in a
//! composition surface, a GPUI popover over the page, and the page's events on stdout.
//! `cargo run --example webview_probe --features linux-webview -- <url>`

// The probe drives only part of the surface's page API (the module allows that itself where no
// web view builds).
#[cfg_attr(any(target_os = "macos", target_os = "windows", feature = "linux-webview"), allow(dead_code))]
#[path = "../src/ui/right_panel/webview.rs"]
mod webview;

use gpui_kit::*;
use std::time::Duration;
use webview::{Page, PageCommand, PageOptions, WebViews};

struct Probe {
    views: WebViews,
    page: Option<Page>,
    url: String,
    lines: Vec<String>,
    popover: bool,
    parked: Option<Page>,
}

impl Render for Probe {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.page.is_none() && self.parked.is_none() && self.views.error().is_none() {
            self.page = self.views.create(
                PageOptions {
                    url: Some(self.url.clone()),
                    zoom: 1.,
                    ..Default::default()
                },
                window,
                cx,
            );
        }
        let lines: Vec<AnyElement> = self
            .lines
            .iter()
            .rev()
            .take(40)
            .map(|line| div().text_xs().child(line.clone()).into_any_element())
            .collect();
        div()
            .size_full()
            .flex()
            .bg(rgb(0xeeeeee))
            .child(
                div()
                    .w(px(360.))
                    .h_full()
                    .p_2()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("toggle")
                            .p_1()
                            .bg(rgb(0xccccff))
                            .child("toggle popover")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.popover = !this.popover;
                                cx.notify();
                            })),
                    )
                    .children(self.views.error().map(|e| div().child(e.to_owned())))
                    .children(lines),
            )
            .child(
                div()
                    .id("page-host")
                    .flex_1()
                    .h_full()
                    .relative()
                    .bg(rgb(0xffffff))
                    .children(self.page.as_ref().map(Page::element))
                    .when(self.popover, |d| {
                        d.child(deferred(
                            anchored().position(point(px(380.), px(40.))).child(
                                div()
                                    .w(px(220.))
                                    .h(px(120.))
                                    .p_2()
                                    .rounded(px(12.))
                                    .bg(rgb(0x3355ff))
                                    .text_color(white())
                                    .child("GPUI popover over the page"),
                            ),
                        ))
                    }),
            )
    }
}

use gpui_kit::prelude::FluentBuilder;

fn main() {
    let url = std::env::args()
        .nth(1)
        .unwrap_or_else(|| "data:text/html,<title>Probe page</title><h1>Hello probe</h1>".into());
    let script: Vec<(u64, PageCommand)> = vec![
        (4, PageCommand::Find { query: "probe".into(), forward: true, new_session: true }),
        (5, PageCommand::Zoom(1.5)),
    ];
    application().run(move |cx: &mut App| {
        gpui_kit::init(cx);
        let (views, events) = WebViews::new();
        let window = cx
            .open_window(
                WindowOptions {
                    window_bounds: Some(WindowBounds::Windowed(Bounds {
                        origin: point(px(0.), px(0.)),
                        size: size(px(1100.), px(780.)),
                    })),
                    ..Default::default()
                },
                |_, cx| {
                    cx.new(|_| Probe {
                        views,
                        page: None,
                        url,
                        lines: Vec::new(),
                        popover: std::env::var_os("PROBE_POPOVER").is_some(),
                        parked: None,
                    })
                },
            )
            .expect("window");
        let entity = window.update(cx, |_, _, cx| cx.entity()).unwrap();
        let log = entity.downgrade();
        cx.spawn(async move |cx| {
            while let Ok((id, event)) = events.recv().await {
                println!("page {id}: {event:?}");
                let _ = log.update(cx, |this, cx| {
                    if event == webview::PageEvent::Exposed {
                        println!("exposed");
                        cx.notify();
                        return;
                    }
                    this.lines.push(format!("{event:?}").chars().take(80).collect());
                    cx.notify();
                });
            }
        })
        .detach();
        if let Some(hide) = std::env::var("PROBE_HIDE").ok().and_then(|s| s.parse::<u64>().ok()) {
            let target = entity.downgrade();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(hide)).await;
                println!("hide");
                let _ = target.update(cx, |this, cx| {
                    if let Some(page) = this.page.take() {
                        page.hide();
                        this.parked = Some(page);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
        for (seconds, command) in script {
            let target = entity.downgrade();
            cx.spawn(async move |cx| {
                cx.background_executor().timer(Duration::from_secs(seconds)).await;
                println!("send {command:?}");
                let _ = target.update(cx, |this, _| {
                    if let Some(page) = &this.page {
                        page.send(command);
                    }
                });
            })
            .detach();
        }
    });
}
