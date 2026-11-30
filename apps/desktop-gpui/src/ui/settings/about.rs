//! About (`AboutSettingsPanel` and `AboutVersionSection` in `SettingsPanels.tsx`,
//! `AboutVersionTitle.tsx`, `MobileAppSettingsRow.tsx`): this app's version and updates, the
//! mobile apps, the Welcome page, and the legal notices.

use super::SettingsView;
use super::kit::{self, choice};
use super::panes::{pretty, sm_outline};
use super::qr;
use crate::ui::popup;
use crate::ui::tracked::tracked;
use crate::ui::widgets::{Typography, tip};
use gpui_kit::component::popover::Popover;
use gpui_kit::component::{ActiveTheme, Icon, h_flex, v_flex};
use gpui_kit::*;

const PRIVACY_POLICY_URL: &str = "https://t3.codes/privacy-policy";

/// `stores` in `MobileAppSettingsRow.tsx`.
const STORES: [(&str, &str, &str, &str); 2] = [
    (
        "iPhone and iPad",
        "App Store",
        "https://apps.apple.com/us/app/t3-code-remote-claude-more/id6787819824",
        "app-icons/Apple.svg",
    ),
    (
        "Android",
        "Google Play",
        "https://play.google.com/store/apps/details?id=com.t3tools.t3code",
        "app-icons/Android.svg",
    ),
];

/// What the desktop shell's updater reports without an update feed
/// (`DesktopUpdates.ts`), which this client has no counterpart for yet.
const NO_FEED: &str = "Automatic updates are not available because no update feed is configured.";

impl SettingsView {
    pub(super) fn render_about(&mut self, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let theme = cx.theme().clone();
        let version = env!("T3_APP_VERSION");
        let (muted, foreground) = (theme.muted_foreground, theme.foreground);
        let title = h_flex().items_baseline().gap_2().child("Version").child(
            div()
                .id("about-copy-version")
                .font_family(theme.mono_font_family.clone())
                .tw(11., 16.)
                .font_weight(FontWeight::MEDIUM)
                .text_color(muted)
                .cursor_pointer()
                .hover(move |s| s.text_color(foreground).underline())
                .tooltip(tip("Copy version"))
                .on_click(move |_, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(version.to_owned()));
                })
                .child(version),
        );
        let check = sm_outline("about-check-updates", "Check for Updates", false, cx)
            .tooltip(tip("Up to date"));
        let track = kit::row("update-track", "Update track")
            .desc(pretty("Switches this app and every connected machine whose database the target release supports."))
            .control(
                div()
                    .id("update-track-tip")
                    .tooltip(tip(
                        "Switching update tracks is not available in the native desktop client yet.",
                    ))
                    .child(
                        kit::select(
                            "update-track",
                            vec![choice("latest", "Stable"), choice("nightly", "Nightly")],
                            "latest",
                            |_, _, _| {},
                        )
                        .enabled(false),
                    ),
            );
        let mobile = h_flex()
            .gap_2()
            .children(STORES.iter().map(|(label, store, url, icon)| {
                let trigger = kit::outline_button(
                    SharedString::from(format!("mobile-app-{store}")),
                    None,
                    "",
                    true,
                    cx,
                )
                .child(
                    Icon::empty()
                        .path(*icon)
                        .size(px(16.))
                        .mx(px(-2.))
                        .text_color(theme.muted_foreground),
                )
                .child(tracked(*label, 0.));
                let (store, url) = (*store, *url);
                Popover::new(SharedString::from(format!("mobile-app-popover-{store}")))
                    .anchor(Anchor::TopRight)
                    .appearance(false)
                    .trigger(popup::trigger(trigger))
                    .content(move |_, _, cx| {
                        let theme = cx.theme().clone();
                        popup::surface(cx).p_4().child(
                            v_flex()
                                .items_center()
                                .gap_3()
                                .child(
                                    div()
                                        .tw(14., 14.)
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(store),
                                )
                                .child(
                                    div()
                                        .tw_xs()
                                        .text_color(theme.muted_foreground)
                                        .child("Scan with your phone camera."),
                                )
                                .child(
                                    div()
                                        .rounded(px(8.))
                                        .bg(white())
                                        .p(px(6.))
                                        .child(qr::qr_code(url, 128., 1)),
                                )
                                .child(
                                    sm_outline(
                                        SharedString::from(format!("open-store-{store}")),
                                        format!("Open {store}"),
                                        true,
                                        cx,
                                    )
                                    .on_click(move |_, _, cx| cx.open_url(url)),
                                ),
                        )
                    })
            }));
        let privacy = sm_outline("about-privacy-policy", "View policy", true, cx)
            .on_click(|_, _, cx| cx.open_url(PRIVACY_POLICY_URL));
        let licenses = sm_outline("about-licenses", "View licenses", false, cx).tooltip(tip(
            "Open source licenses are not available in the native desktop client yet.",
        ));
        let stores = self.stores.clone();
        let welcome = sm_outline("about-welcome", "Open", true, cx).on_click(move |_, _, cx| {
            stores.navigate(
                crate::state::Route::Page(crate::state::Page::Welcome {
                    review_projects: false,
                }),
                cx,
            )
        });
        let mut app = kit::section("App").child(
            kit::row("app-version", title)
                .desc(pretty(NO_FEED))
                .control(check),
        );
        app = app.child(track).child(
            kit::row("mobile-app", "Mobile app")
                .desc(pretty("Connect to your server from your phone or tablet."))
                .control(mobile),
        );
        if !self.stores.config.read(cx).config.raw.is_null() {
            app = app.child(
                kit::row("welcome-page", "Welcome page")
                    .desc(pretty(
                        "See your agents, import projects, and set up your phone.",
                    ))
                    .control(welcome),
            );
        }
        vec![
            app.into_any_element(),
            kit::section("Legal")
                .child(
                    kit::row("privacy-policy", "Privacy policy")
                        .desc(pretty("How we handle your data, including the pseudonymous product usage data T3 Code collects."))
                        .control(privacy),
                )
                .child(
                    kit::row("open-source-licenses", "Open source licenses")
                        .desc(pretty("Notices for dependencies, assets, and optional tools used by T3 Code."))
                        .control(licenses),
                )
                .into_any_element(),
        ]
    }
}
