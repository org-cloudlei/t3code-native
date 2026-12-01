//! An HTML file shown as a page (`WorkspaceBrowserPreview` → `BrowserDocumentFrame`'s
//! `FileDocument`): the file's signed asset URL in a platform web view of its own, with no stored
//! data. WebKitGTK runs on one thread per process and the Browser surface owns it, so on Linux
//! the page can't show here.

use super::{Target, fetch, loading};
use crate::ui::right_panel::webview::{Page, PageEvent, PageOptions, WebViews};
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::*;

struct Pages(WebViews);

impl Global for Pages {}

fn unavailable() -> Option<&'static str> {
    if cfg!(target_os = "linux") {
        return Some("This build of T3 Code can't show web pages in file previews.");
    }
    WebViews::unavailable()
}

fn create(url: String, window: &mut Window, cx: &mut App) -> Result<Page, String> {
    if !cx.has_global::<Pages>() {
        let (webviews, events) = WebViews::new();
        cx.set_global(Pages(webviews));
        cx.spawn(async move |cx| {
            while let Ok((_, event)) = events.recv().await {
                if let PageEvent::OpenTab(url) = event {
                    cx.update(|cx| cx.open_url(&url));
                }
            }
        })
        .detach();
    }
    let options = PageOptions {
        url: Some(url),
        data_dir: None,
        incognito: true,
        zoom: 1.,
    };
    cx.update_global::<Pages, _>(|pages, cx| {
        pages
            .0
            .create(options, window, cx)
            .ok_or_else(|| pages.0.error().unwrap_or("The page could not be shown.").to_owned())
    })
}

enum State {
    Minting,
    Url(String),
    Shown(Page),
    Failed(String),
}

pub struct HtmlPreview {
    state: State,
    _mint: Option<Task<()>>,
}

impl HtmlPreview {
    pub fn new(target: Target, cx: &mut Context<Self>) -> Self {
        if let Some(reason) = unavailable() {
            return Self {
                state: State::Failed(reason.into()),
                _mint: None,
            };
        }
        let client = crate::state::Stores::get(cx).client.clone();
        let resource = target.resource(true, false);
        let mint = cx.spawn(async move |this, cx| {
            let url = fetch::url(&client, &resource).await;
            let _ = this.update(cx, |this, cx| {
                this.state = match url {
                    Ok(url) => State::Url(url),
                    Err(_) => State::Failed("Unable to load file preview.".into()),
                };
                cx.notify();
            });
        });
        Self {
            state: State::Minting,
            _mint: Some(mint),
        }
    }
}

impl HtmlPreview {
    /// Takes the page off screen while its tab isn't showing.
    pub fn hide(&self) {
        if let State::Shown(page) = &self.state {
            page.hide();
        }
    }
}

impl Render for HtmlPreview {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let State::Url(url) = &self.state {
            self.state = match create(url.clone(), window, cx) {
                Ok(page) => State::Shown(page),
                Err(error) => State::Failed(error),
            };
        }
        match &self.state {
            State::Minting | State::Url(_) => loading(cx),
            State::Shown(page) => div()
                .flex_1()
                .min_h_0()
                .size_full()
                .child(page.element())
                .into_any_element(),
            State::Failed(message) => v_flex()
                .flex_1()
                .min_h_0()
                .size_full()
                .items_center()
                .justify_center()
                .px_6()
                .text_center()
                .tw(12., 19.5)
                .text_color(cx.theme().danger)
                .child(crate::i18n::t(message))
                .into_any_element(),
        }
    }
}
