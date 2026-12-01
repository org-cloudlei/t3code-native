//! Open source licenses (`OpenSourceLicenses.tsx`, from About): every third-party notice this
//! app ships, searchable, each opening to its text. The manifest is `assets/
//! third-party-licenses.json` (`scripts/sync-licenses.mjs`): the server's npm packages and this
//! binary's Rust crates in the web's schema, with identical texts stored once. Over a thousand
//! rows, so the page is a virtual list rather than the settings body's plain scroll.

use crate::i18n::{t, t_with};
use crate::ui::settings::kit::jsx;
use super::SettingsView;
use super::kit;
use crate::ui::widgets::{Typography, lucide, tip};
use gpui_kit::assets::IconName as Lucide;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme, h_flex, v_flex};
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde::Deserialize;
use std::sync::{Arc, OnceLock};

static MANIFEST_JSON: &[u8] = include_bytes!("../../../assets/third-party-licenses.json");
static MANIFEST: OnceLock<Result<Arc<Manifest>, String>> = OnceLock::new();

/// A row's fixed height (`min-h-9`).
const ROW: f32 = 36.;

#[derive(Deserialize)]
struct RawManifest {
    #[serde(rename = "schemaVersion")]
    schema_version: u32,
    texts: Vec<String>,
    entries: Vec<RawEntry>,
}

#[derive(Deserialize)]
struct RawEntry {
    bundles: Vec<String>,
    license: String,
    name: String,
    #[serde(rename = "sourceUrl")]
    source_url: Option<String>,
    version: Option<String>,
    notice: Vec<usize>,
}

pub(super) struct Entry {
    name: SharedString,
    version: Option<SharedString>,
    license: String,
    /// The bundle ids, labelled where the row shows (`formatLicenseBundles`).
    bundles: Vec<String>,
    source_url: Option<SharedString>,
    notice: SharedString,
    /// What `filterThirdPartyLicenseEntries` searches: name, version, license and bundle ids.
    searchable: String,
}

pub(super) struct Manifest {
    entries: Vec<Entry>,
}

/// `BUNDLE_LABELS` (`packages/shared/src/thirdPartyLicenses.ts`).
fn bundle_label(bundle: &str) -> String {
    match bundle {
        "android" => "Android".into(),
        "ios" => "iOS".into(),
        "assets" => t("Assets"),
        "desktop" => t("Desktop"),
        "device-tools" => t("Device tools"),
        "mobile" => t("Mobile"),
        "server" => t("Server"),
        "web" => t("Web"),
        other => other.into(),
    }
}

fn decode(bytes: &[u8]) -> Result<Manifest, String> {
    let raw: RawManifest = serde_json::from_slice(bytes)
        .map_err(|_| "The open-source license manifest has an unsupported format.".to_owned())?;
    if raw.schema_version != 1 {
        return Err("The open-source license manifest has an unsupported format.".into());
    }
    let texts = raw.texts;
    let entries = raw
        .entries
        .into_iter()
        .enumerate()
        .map(|(index, entry)| {
            let notice = entry
                .notice
                .iter()
                .map(|i| texts.get(*i).map(String::as_str))
                .collect::<Option<Vec<_>>>()
                .ok_or_else(|| format!("License entry {} has an invalid shape.", index + 1))?
                .join("\n\n");
            let searchable = [
                Some(entry.name.as_str()),
                entry.version.as_deref(),
                Some(entry.license.as_str()),
            ]
            .into_iter()
            .flatten()
            .chain(entry.bundles.iter().map(String::as_str))
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase();
            Ok(Entry {
                license: entry.license,
                bundles: entry.bundles,
                name: entry.name.into(),
                version: entry.version.map(Into::into),
                source_url: entry
                    .source_url
                    .filter(|url| url.starts_with("http://") || url.starts_with("https://"))
                    .map(Into::into),
                notice: notice.into(),
                searchable,
            })
        })
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Manifest { entries })
}

/// `filterThirdPartyLicenseEntries`: every term of the query, anywhere in the searchable text.
fn filter(manifest: &Manifest, query: &str) -> Vec<usize> {
    let terms: Vec<String> = query
        .split_whitespace()
        .map(str::to_lowercase)
        .collect();
    manifest
        .entries
        .iter()
        .enumerate()
        .filter(|(_, entry)| terms.iter().all(|term| entry.searchable.contains(term)))
        .map(|(index, _)| index)
        .collect()
}

pub(super) struct LicensesState {
    manifest: Option<Result<Arc<Manifest>, String>>,
    pub search: Entity<InputState>,
    query: String,
    search_open: bool,
    /// The entry whose notice is open; one at a time, as the web's.
    open: Option<usize>,
    filtered: Vec<usize>,
    pub list: ListState,
    _subscription: Subscription,
}

impl LicensesState {
    pub fn new(window: &mut Window, cx: &mut Context<SettingsView>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search licenses"));
        let subscription = cx.subscribe_in(
            &search,
            window,
            |this, state, event: &InputEvent, _, cx| match event {
                InputEvent::Change => {
                    this.licenses.query = state.read(cx).value().to_string();
                    this.licenses.refilter();
                    cx.notify();
                }
                InputEvent::Blur if this.licenses.query.is_empty() => {
                    this.licenses.search_open = false;
                    cx.notify();
                }
                _ => {}
            },
        );
        Self {
            manifest: MANIFEST.get().cloned(),
            search,
            query: String::new(),
            search_open: false,
            open: None,
            filtered: Vec::new(),
            list: ListState::new(0, ListAlignment::Top, px(800.)),
            _subscription: subscription,
        }
        .refiltered()
    }

    fn refiltered(mut self) -> Self {
        self.refilter();
        self
    }

    fn refilter(&mut self) {
        self.filtered = match &self.manifest {
            Some(Ok(manifest)) => filter(manifest, &self.query),
            _ => Vec::new(),
        };
        // The page's head, then a row per notice (or the one empty or loading row), then its
        // bottom padding.
        let rows = self.filtered.len().max(1);
        self.list.reset_with_uniform_height(rows + 2, px(ROW));
    }
}

impl SettingsView {
    /// Decodes the manifest off the main thread the first time the page opens.
    pub(super) fn load_licenses(&mut self, cx: &mut Context<Self>) {
        if self.licenses.manifest.is_some() {
            return;
        }
        if let Some(manifest) = MANIFEST.get() {
            self.licenses.manifest = Some(manifest.clone());
            self.licenses.refilter();
            return;
        }
        let task = cx
            .background_executor()
            .spawn(async { decode(MANIFEST_JSON).map(Arc::new) });
        cx.spawn(async move |this, cx| {
            let manifest = task.await;
            let manifest = MANIFEST.get_or_init(|| manifest).clone();
            let _ = this.update(cx, |this, cx| {
                this.licenses.manifest = Some(manifest);
                this.licenses.refilter();
                cx.notify();
            });
        })
        .detach();
    }

    fn toggle_license(&mut self, entry: usize, cx: &mut Context<Self>) {
        let previous = self.licenses.open.take();
        if previous != Some(entry) {
            self.licenses.open = Some(entry);
        }
        for index in [previous, self.licenses.open].into_iter().flatten() {
            if let Some(row) = self.licenses.filtered.iter().position(|e| *e == index) {
                self.licenses.list.remeasure_items(row + 1..row + 2);
            }
        }
        cx.notify();
    }

    fn open_license_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.licenses.search_open = true;
        self.licenses
            .search
            .update(cx, |state, cx| state.focus(window, cx));
        cx.notify();
    }

    fn close_license_search(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.licenses.search_open = false;
        self.licenses.query.clear();
        self.licenses
            .search
            .update(cx, |state, cx| state.set_value("", window, cx));
        self.licenses.refilter();
        // Settings keeps Escape: focus returns to the modal, not to a control.
        self.focus.focus(window, cx);
        cx.notify();
    }

    /// The page as a virtual list, in place of the settings body's scroll.
    pub(super) fn render_licenses(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let view = cx.entity().downgrade();
        list(self.licenses.list.clone(), move |index, window, cx| {
            view.update(cx, |this, cx| this.render_license_item(index, window, cx))
                .unwrap_or_else(|_| div().into_any_element())
        })
        .size_full()
        .into_any_element()
    }

    /// A list item inside the page's column (`WorkspacePageContainer` readable width).
    fn page_column(content: impl IntoElement) -> Div {
        div()
            .w_full()
            .px(px(6.))
            .child(div().w_full().max_w(px(896.)).mx_auto().px_6().child(content))
    }

    fn render_license_item(
        &mut self,
        index: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> AnyElement {
        let theme = cx.theme().clone();
        let rows = self.licenses.filtered.len().max(1);
        if index == 0 {
            return Self::page_column(
                v_flex()
                    .pt_6()
                    .gap_8()
                    .child(self.scope_sentence(cx))
                    .child(self.render_license_header(window, cx))
                    // The section's `space-y-2.5` down to the card.
                    .pb(px(10.)),
            )
            .into_any_element();
        }
        if index > rows {
            return div().h(px(48.)).into_any_element();
        }
        let row = index - 1;
        let card = |content: AnyElement, cx: &App| {
            let border = cx.theme().border.opacity(0.6);
            div()
                .bg(kit_card(cx))
                .border_l_1()
                .border_r_1()
                .border_color(border)
                .when(row == 0, |d| d.border_t_1().rounded_t(px(12.)))
                .when(row + 1 == rows, |d| d.border_b_1().rounded_b(px(12.)))
                .overflow_hidden()
                .child(content)
        };
        let content = match &self.licenses.manifest {
            None => div()
                .px_4()
                .py_5()
                .tw_sm()
                .line_height(px(24.))
                .text_color(theme.muted_foreground)
                .child(jsx("Loading open-source notices…"))
                .into_any_element(),
            Some(Err(message)) => v_flex()
                .items_start()
                .gap_3()
                .px_4()
                .py_5()
                .child(
                    v_flex()
                        .gap_1()
                        .child(
                            div()
                                .tw_sm()
                                .font_weight(FontWeight::MEDIUM)
                                .text_color(theme.foreground)
                                .child(jsx("Open-source notices are unavailable")),
                        )
                        .child(
                            div()
                                .tw_xs()
                                .text_color(theme.muted_foreground.opacity(0.8))
                                .child(t(message)),
                        ),
                )
                .into_any_element(),
            Some(Ok(_)) if self.licenses.filtered.is_empty() => div()
                .px_4()
                .py_8()
                .text_center()
                .tw_sm()
                .line_height(px(24.))
                .text_color(theme.muted_foreground)
                .child(jsx("No licenses match that search."))
                .into_any_element(),
            Some(Ok(manifest)) => {
                let entry_index = self.licenses.filtered[row];
                let manifest = manifest.clone();
                self.render_license_row(entry_index, &manifest.entries[entry_index], cx)
            }
        };
        Self::page_column(card(content, cx)).into_any_element()
    }

    /// `SettingsSection`'s header: the title, then the count and the search.
    fn render_license_header(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let total = match &self.licenses.manifest {
            Some(Ok(manifest)) => Some(manifest.entries.len()),
            _ => None,
        };
        let action = total.map(|total| {
            let filtered = self.licenses.filtered.len();
            let count = div()
                .flex_none()
                .tw_xs()
                .text_color(theme.muted_foreground)
                .child(if filtered == total {
                    t_with(
                        "{count, plural, one {{count} notices} other {{count} notices}}",
                        &[("count", &crate::i18n::number(total))],
                    )
                } else {
                    t_with("{filtered} of {total}", &[("filtered", &filtered.to_string()), ("total", &total.to_string())])
                });
            if !self.licenses.search_open {
                h_flex()
                    .gap(px(6.))
                    .child(count)
                    .child(
                        kit::micro_button("search-licenses", Lucide::Search, cx)
                            .tooltip(tip(t("Search licenses")))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.open_license_search(window, cx)
                            })),
                    )
                    .into_any_element()
            } else {
                let frame = h_flex()
                    .w(px(176.))
                    .h(px(28.))
                    .pl(px(9.))
                    .gap(px(6.))
                    .rounded(px(8.))
                    .border_1()
                    .border_color(theme.input)
                    .bg(crate::ui::dialog::control_fill(cx))
                    .shadow(crate::ui::dialog::control_shadow());
                let search = crate::ui::widgets::input_focus_ring(
                    frame,
                    &self.licenses.search.read(cx).focus_handle(cx),
                    cx,
                )
                .capture_action(cx.listener(|this, _: &Escape, window, cx| {
                    cx.stop_propagation();
                    this.close_license_search(window, cx);
                }))
                .child(
                    lucide(Lucide::Search)
                        .size(px(12.))
                        .flex_none()
                        .text_color(theme.muted_foreground),
                )
                .child(
                    div().flex_1().min_w_0().child(
                        Input::new(&self.licenses.search)
                            .appearance(false)
                            .h(px(26.))
                            .px_0()
                            .pr(px(9.))
                            .py_0()
                            .text_size(px(14.)),
                    ),
                );
                h_flex()
                    .gap_2()
                    .child(count)
                    .child(search)
                    .into_any_element()
            }
        });
        h_flex()
            .min_h(px(28.))
            .px_4()
            .gap_4()
            .items_start()
            .justify_between()
            .child(
                div()
                    .min_h(px(28.))
                    .flex()
                    .items_center()
                    .tw_base()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(theme.foreground)
                    .child(t("Third-party notices")),
            )
            .children(action.map(|action| {
                h_flex()
                    .min_h(px(28.))
                    .min_w(px(28.))
                    .justify_end()
                    .child(action)
            }))
            .into_any_element()
    }

    /// `LicenseNoticeRow`.
    fn render_license_row(&self, index: usize, entry: &Entry, cx: &mut Context<Self>) -> AnyElement {
        let theme = cx.theme().clone();
        let open = self.licenses.open == Some(index);
        let hover = kit_card(cx).blend(theme.muted.opacity(0.35));
        let source = entry.source_url.clone().map(|url| {
            kit::micro_button(
                SharedString::from(format!("license-source-{index}")),
                Lucide::ExternalLink,
                cx,
            )
            .mr_4()
            .tooltip(tip(t("Project source")))
            .on_click(move |_, _, cx| cx.open_url(&url))
        });
        v_flex()
            .child(
                h_flex()
                    .id(SharedString::from(format!("license-{index}")))
                    .min_h(px(ROW))
                    .hover(move |s| s.bg(hover))
                    .child(
                        h_flex()
                            .id(SharedString::from(format!("license-trigger-{index}")))
                            .min_h(px(ROW))
                            .min_w_0()
                            .flex_1()
                            .gap(px(10.))
                            .px_4()
                            .cursor_pointer()
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_license(index, cx)))
                            .child(
                                lucide(if open {
                                    Lucide::ChevronDown
                                } else {
                                    Lucide::ChevronRight
                                })
                                .size(px(14.))
                                .flex_none()
                                .text_color(theme.muted_foreground),
                            )
                            .child(
                                h_flex()
                                    .min_w_0()
                                    .flex_1()
                                    .items_baseline()
                                    .gap_2()
                                    .child(
                                        div()
                                            .min_w_0()
                                            .truncate()
                                            .tw_sm()
                                            .font_weight(FontWeight::MEDIUM)
                                            .text_color(theme.foreground)
                                            .child(entry.name.clone()),
                                    )
                                    .children(entry.version.clone().map(|version| {
                                        div()
                                            .flex_none()
                                            .font_family(theme.mono_font_family.clone())
                                            .tw_xs()
                                            .text_color(theme.muted_foreground)
                                            .child(version)
                                    })),
                            )
                            .child(
                                div()
                                    .flex_none()
                                    .max_w(relative(0.42))
                                    .truncate()
                                    .tw_xs()
                                    .text_color(theme.muted_foreground)
                                    .child(format!(
                                        "{} · {}",
                                        entry.license,
                                        entry.bundles.iter().map(|b| bundle_label(b)).collect::<Vec<_>>().join(", ")
                                    )),
                            ),
                    )
                    .children(source),
            )
            .when(open, |d| {
                d.child(
                    div().px_10().pt_1().pb_4().child(
                        div()
                            .max_w(px(547.))
                            .font_family(theme.mono_font_family.clone())
                            .tw(12., 20.)
                            .text_color(theme.foreground.opacity(0.8))
                            .child(entry.notice.clone()),
                    ),
                )
            })
            .into_any_element()
    }
}

/// `SettingsGroup`'s `bg-card/40` over the page.
fn kit_card(cx: &App) -> Hsla {
    cx.theme()
        .background
        .blend(crate::theme::extra(cx).card.opacity(0.4))
}

#[cfg(test)]
mod tests {
    use super::{MANIFEST_JSON, decode, filter};

    #[test]
    fn the_bundled_manifest_decodes_and_filters_like_the_web() {
        let manifest = decode(MANIFEST_JSON).expect("manifest");
        assert!(manifest.entries.len() > 100);
        let gpui = filter(&manifest, "gpui-pre desktop");
        assert!(!gpui.is_empty());
        assert!(
            gpui.iter()
                .all(|i| manifest.entries[*i].name.contains("gpui-pre"))
        );
        assert_eq!(filter(&manifest, "").len(), manifest.entries.len());
        assert!(filter(&manifest, "no-such-package-anywhere").is_empty());
    }
}
