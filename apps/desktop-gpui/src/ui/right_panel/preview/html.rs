//! An HTML file shown as a page (`WorkspaceBrowserPreview` → `BrowserDocumentFrame`'s
//! `FileDocument`): the file's signed asset URL in a platform web view of its own, with no stored
//! data, made by the Browser surface's store, which owns the window's web views (WebKitGTK runs
//! on one thread per process).

use super::{Target, fetch, loading};
use crate::ui::right_panel::webview::{Page, PageEvent, PageOptions, WebViews};
use crate::ui::widgets::Typography;
use gpui_kit::component::{ActiveTheme, v_flex};
use gpui_kit::*;

enum State {
    Minting,
    Url(String),
    Shown(Page),
    Failed(String),
}

pub struct HtmlPreview {
    state: State,
    _mint: Option<Task<()>>,
    _events: Option<Task<()>>,
}

impl HtmlPreview {
    pub fn new(target: Target, cx: &mut Context<Self>) -> Self {
        if let Some(reason) = WebViews::unavailable() {
            return Self {
                state: State::Failed(reason.into()),
                _mint: None,
                _events: None,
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
            _events: None,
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
            let options = PageOptions {
                url: Some(url.clone()),
                data_dir: None,
                incognito: true,
                zoom: 1.,
            };
            self.state = match crate::ui::right_panel::browser::create_page(options, window, cx) {
                Ok((page, events)) => {
                    self._events = Some(cx.spawn(async move |this, cx| {
                        while let Ok(event) = events.recv().await {
                            let open = this.update(cx, |_, cx| match event {
                                PageEvent::OpenTab(url) => cx.open_url(&url),
                                // The page's window left GPUI content uncovered.
                                PageEvent::Exposed => cx.notify(),
                                _ => {}
                            });
                            if open.is_err() {
                                break;
                            }
                        }
                    }));
                    State::Shown(page)
                }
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
