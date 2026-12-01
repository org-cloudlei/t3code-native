//! A file tab's previews for what is not text (`FilePreviewPanel`'s media and document branches,
//! `AttachmentFilePreview`): the bytes come through the server's signed asset routes, and each
//! kind has its viewer. `fileSurfaceChrome.tsx`'s loading, failure and notice states live here.

pub mod archive;
pub mod audio;
pub mod css;
pub mod document;
pub mod epub;
pub mod epub_doc;
pub mod epub_view;
pub mod fetch;
pub mod font;
pub mod html;
pub mod image;
pub mod markdown;
pub mod mathml;
pub mod mermaid;
pub mod mode;
pub mod notebook;
pub mod odf;
pub mod odf_crypto;
pub mod office;
pub mod office_crypto;
pub mod pages;
pub mod pdf;
pub mod pdf_text;
pub mod rtf;
pub mod sheet;
pub mod sheet_grid;
pub mod sqlite;
pub mod stretch;
pub mod table;
pub mod text_layer;
pub mod woff2;
pub mod word;
pub mod xml;

use crate::i18n::t_jsx;
use crate::i18n::t;
use crate::theme;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::rc::Rc;

/// Where a workspace file's bytes are read from (`workspaceAssetResource`): a thread's
/// `workspace-file` inside its folder or `media-file` outside it, a draft's
/// `draft-workspace-file`.
#[derive(Clone, Debug, PartialEq)]
pub struct Target {
    pub thread_id: Option<String>,
    pub cwd: String,
    pub relative_path: String,
}

impl Target {
    pub fn absolute(&self) -> String {
        if self.relative_path.starts_with('/') {
            return self.relative_path.clone();
        }
        std::path::Path::new(&self.cwd)
            .join(&self.relative_path)
            .to_string_lossy()
            .into_owned()
    }

    pub fn name(&self) -> String {
        self.relative_path
            .rsplit(['/', '\\'])
            .next()
            .unwrap_or(&self.relative_path)
            .to_owned()
    }

    /// The resource a preview loads: `workspace-file` for media shown inline, `media-file` for
    /// documents, and with `download` the `attachment` disposition a save asks for.
    pub fn resource(&self, workspace: bool, download: bool) -> Value {
        let path = self.absolute();
        let inside = !self.relative_path.starts_with('/');
        let mut resource = match &self.thread_id {
            None => json!({"_tag": "draft-workspace-file", "cwd": self.cwd, "path": path}),
            Some(thread) => json!({
                "_tag": if workspace && inside { "workspace-file" } else { "media-file" },
                "threadId": thread,
                "path": path,
            }),
        };
        if download {
            resource["disposition"] = json!("attachment");
        }
        resource
    }
}

/// `externalUrl` (`office/links.ts`): a document's link address, normalized, when it is a web or
/// mail address; any other, such as `javascript:` or `file:`, stays text.
pub fn external_url(href: &str) -> Option<String> {
    let url = url::Url::parse(href.trim()).ok()?;
    matches!(url.scheme(), "http" | "https" | "mailto").then(|| url.to_string())
}

/// A preview's `window.open(url, "_blank")`: Electron's window-open handler hands web addresses to
/// the system browser and refuses every other.
pub fn open_external(url: &str, cx: &mut App) {
    if let Ok(url) = url::Url::parse(url)
        && matches!(url.scheme(), "http" | "https")
    {
        cx.open_url(url.as_str());
    }
}

/// `Spinner`: turning only while something loads.
pub fn spinner(size: f32, cx: &App) -> AnyElement {
    lucide(Lucide::LoaderCircle)
        .size(px(size))
        .flex_none()
        .text_color(cx.theme().muted_foreground)
        .with_animation(
            "preview-spinner",
            Animation::new(std::time::Duration::from_secs(1)).repeat(),
            |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
        )
        .into_any_element()
}

/// `FileSurfaceLoading`: a large spinner in the middle.
pub fn loading(cx: &App) -> AnyElement {
    div()
        .flex_1()
        .min_h_0()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .child(spinner(24., cx))
        .into_any_element()
}

/// What "Try again" runs.
pub type Retry = Rc<dyn Fn(&mut App)>;

/// `FileSurfaceFailure`: the message in the destructive color, and "Try again" when it can. The
/// previews keep their failures in English, so a language switch reaches them here.
pub fn failure(message: impl Into<SharedString>, retry: Option<Retry>, cx: &App) -> AnyElement {
    let message = t(&message.into());
    let theme = cx.theme();
    let accent = theme.accent;
    v_flex()
        .flex_1()
        .min_h_0()
        .size_full()
        .items_center()
        .justify_center()
        .gap_3()
        .px_6()
        .text_center()
        .tw(12., 19.5)
        .child(div().text_color(theme.danger).child(message))
        .when_some(retry, |d, retry| {
            d.child(
                div()
                    .id("preview-retry")
                    .rounded(px(6.))
                    .border_1()
                    .border_color(theme.input)
                    .px(px(10.))
                    .py_1()
                    .tw_xs()
                    .text_color(theme.foreground)
                    .cursor_pointer()
                    .hover(move |s| s.bg(accent))
                    .child(t_jsx("Try again"))
                    .on_click(move |_, _, cx| retry(cx)),
            )
        })
        .into_any_element()
}

/// `FileSurfaceNotice`: the warning strip under a subheader.
pub fn notice(text: impl Into<SharedString>, cx: &App) -> AnyElement {
    let extra = theme::extra(cx);
    let dark = cx.theme().is_dark();
    // `--warning-surface`: the warning at 8% (16% in dark), over the panel.
    let surface = cx
        .theme()
        .background
        .blend(extra.warning.opacity(if dark { 0.16 } else { 0.08 }));
    div()
        .flex_none()
        .border_b_1()
        .border_color(extra.warning.opacity(0.2))
        .bg(surface)
        .px_3()
        .py(px(6.))
        .tw_2xs()
        .text_color(extra.warning_foreground)
        .child(text.into())
        .into_any_element()
}

/// "No preview for this file", with the extension's app hint.
pub fn unsupported(name: &str, detail: Option<String>, cx: &App) -> AnyElement {
    let theme = cx.theme();
    let extension = name
        .rsplit_once('.')
        .filter(|(stem, ext)| !stem.is_empty() && !ext.is_empty())
        .map(|(_, ext)| ext.to_owned());
    let hint = detail.unwrap_or_else(|| match extension {
        Some(ext) => crate::i18n::t_text("Save it to open in an app that supports {1} files.", &[&ext], None),
        None => t_jsx("Save it to open in an app that supports this format."),
    });
    v_flex()
        .flex_1()
        .min_h_0()
        .size_full()
        .items_center()
        .justify_center()
        .gap_1()
        .px_6()
        .text_center()
        .child(
            div()
                .tw_sm()
                .font_weight(FontWeight::MEDIUM)
                .child(t_jsx("No preview for this file")),
        )
        .child(
            div()
                .max_w(px(384.))
                .tw(12., 19.5)
                .text_color(theme.muted_foreground)
                .child(hint),
        )
        .into_any_element()
}

/// `FileSurfaceAction`: a 28px ghost button, or a toggle when `pressed` is known; disabled ones
/// sit at 64% with no pointer. `label` is the English message; the tooltip shows it translated.
pub fn action(
    id: impl Into<ElementId>,
    icon: Lucide,
    label: impl Into<SharedString>,
    pressed: Option<bool>,
    enabled: bool,
    cx: &App,
) -> Stateful<Div> {
    let theme = cx.theme();
    let accent = theme.accent;
    let color = match pressed {
        Some(_) => theme.foreground.opacity(0.8),
        None => theme::extra(cx).icon_muted,
    };
    let label: SharedString = label.into();
    let selector = label.clone();
    div()
        .id(id.into())
        .debug_selector(move || selector.to_string())
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .when(pressed == Some(true), |d| d.bg(accent))
        .map(|d| {
            if enabled {
                d.cursor_pointer().hover(move |d| d.bg(accent))
            } else {
                d.opacity(0.64)
            }
        })
        .tooltip(tip(t(&label)))
        .child(lucide(icon).size(px(14.)).text_color(color))
}

/// The strip under a preview's subheader (`min-h-10 border-b border-border/60 px-3 text-xs`).
pub fn toolbar(cx: &App) -> Div {
    h_flex()
        .min_h(px(40.))
        .flex_none()
        .flex_wrap()
        .gap_1()
        .px_2()
        .py_1()
        .border_b_1()
        .border_color(cx.theme().border.opacity(0.6))
        .tw_xs()
        .text_color(cx.theme().muted_foreground)
}

/// A password prompt's field and its Enter subscription, made with the first prompt.
pub type PasswordField = Option<(Entity<gpui_kit::component::input::InputState>, Subscription)>;

/// The prompt's password field, made with the first prompt (it needs the window); Enter runs
/// `unlock`.
pub fn password_input<V: 'static>(
    slot: &mut PasswordField,
    unlock: fn(&mut V, &mut Window, &mut Context<V>),
    window: &mut Window,
    cx: &mut Context<V>,
) -> Entity<gpui_kit::component::input::InputState> {
    use gpui_kit::component::input::{InputEvent, InputState};
    if let Some((input, _)) = slot {
        return input.clone();
    }
    let input = cx.new(|cx| InputState::new(window, cx).masked(true));
    let subscription = cx.subscribe_in(&input, window, move |this, _, event: &InputEvent, window, cx| {
        if let InputEvent::PressEnter { .. } = event {
            unlock(this, window, cx);
        }
    });
    *slot = Some((input.clone(), subscription));
    input
}

/// The typed password, taken out of the field.
pub fn take_password(
    slot: &PasswordField,
    window: &mut Window,
    cx: &mut App,
) -> Option<String> {
    let (input, _) = slot.as_ref()?;
    let password = input.read(cx).value().to_string();
    if password.is_empty() {
        return None;
    }
    input.update(cx, |state, cx| state.set_value("", window, cx));
    Some(password)
}

/// `FilePasswordPrompt`: what the file needs, a password field and Unlock.
pub fn password_prompt(
    input: &Entity<gpui_kit::component::input::InputState>,
    incorrect: bool,
    on_unlock: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> AnyElement {
    let theme = cx.theme();
    let focus = input.read(cx).focus_handle(cx);
    let field = crate::ui::widgets::input_focus_ring(
        div()
            .flex_1()
            .min_w_0()
            .h(px(32.))
            .rounded(px(8.))
            .border_1()
            .border_color(theme.input)
            .bg(crate::ui::dialog::control_fill(cx))
            .shadow(crate::ui::dialog::control_shadow())
            .flex()
            .items_center()
            .debug_selector(|| "File password".into())
            .child(
                gpui_kit::component::input::Input::new(input)
                    .appearance(false)
                    .px(px(11.))
                    .h(px(30.))
                    .tw_sm(),
            ),
        &focus,
        cx,
    );
    v_flex()
        .flex_1()
        .min_h_0()
        .size_full()
        .items_center()
        .justify_center()
        .gap_3()
        .p_4()
        .child(div().tw_sm().child(t(if incorrect {
            "Incorrect password. Try again."
        } else {
            "This file requires a password."
        })))
        .child(
            h_flex()
                .w_full()
                .max_w(px(320.))
                .gap_2()
                .child(field)
                .child(
                    crate::ui::dialog::button(
                        "file-unlock",
                        None,
                        t_jsx("Unlock"),
                        crate::ui::dialog::Variant::Primary,
                        cx,
                    )
                    .on_click(on_unlock),
                ),
        )
        .into_any_element()
}

/// Writes fetched bytes to a path the user picks (`useFileDownload`'s blob download).
pub fn save_as(name: String, bytes: Rc<Vec<u8>>, cx: &mut App) {
    let directory = dirs::download_dir().unwrap_or_else(std::env::temp_dir);
    let target = cx.prompt_for_new_path(&directory, Some(&name));
    let stores = crate::state::Stores::get(cx);
    cx.spawn(async move |cx| {
        let Ok(Ok(Some(target))) = target.await else {
            return;
        };
        if let Err(error) = std::fs::write(&target, bytes.as_slice()) {
            let toast = crate::state::Toast::error(t("Could not save file")).description(error.to_string());
            cx.update(|cx| stores.show_toast(toast, cx));
        }
    })
    .detach();
}

/// `WorkspacePdfSaveAction` and the attachment frame's Save: the file's bytes, then a path.
pub fn download(target: &Target, cx: &mut App) {
    let resource = target.resource(false, true);
    let name = target.name();
    let reply = fetch::bytes(resource, fetch::MAX_DOWNLOAD, cx);
    let stores = crate::state::Stores::get(cx);
    cx.spawn(async move |cx| {
        match reply.recv().await {
            Ok(Ok(bytes)) => {
                cx.update(|cx| save_as(name, Rc::new(bytes), cx));
            }
            Ok(Err(error)) => {
                let toast = crate::state::Toast::error(t("Could not save file")).description(t(&error));
                cx.update(|cx| stores.show_toast(toast, cx));
            }
            Err(_) => {}
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use super::Target;
    use serde_json::json;

    #[test]
    fn resources_follow_workspace_asset_resource() {
        let target = Target {
            thread_id: Some("t1".into()),
            cwd: "/repo".into(),
            relative_path: "img/a.png".into(),
        };
        assert_eq!(
            target.resource(true, false),
            json!({"_tag": "workspace-file", "threadId": "t1", "path": "/repo/img/a.png"})
        );
        assert_eq!(
            target.resource(false, true),
            json!({"_tag": "media-file", "threadId": "t1", "path": "/repo/img/a.png", "disposition": "attachment"})
        );
        let host = Target {
            relative_path: "/etc/a.png".into(),
            ..target.clone()
        };
        assert_eq!(host.resource(true, false)["_tag"], "media-file");
        let draft = Target {
            thread_id: None,
            ..target
        };
        assert_eq!(draft.resource(true, false)["_tag"], "draft-workspace-file");
        assert_eq!(draft.name(), "a.png");
    }
}
