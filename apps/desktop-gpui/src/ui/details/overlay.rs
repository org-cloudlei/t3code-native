//! The window-level layer the card's controls open their dialogs in. The root view renders it
//! over everything else (`DialogPortal`).

use gpui_kit::*;

struct Layers {
    dialogs: Entity<DialogHost>,
}

impl Global for Layers {}

/// Creates the layers once, before the first frame needs them.
pub fn init(cx: &mut App) {
    if cx.has_global::<Layers>() {
        return;
    }
    let dialogs = cx.new(|_| DialogHost {
        dialog: None,
        restore: None,
    });
    cx.set_global(Layers { dialogs });
}

/// What the root view draws last: an open dialog.
pub fn views(cx: &App) -> Vec<AnyView> {
    cx.try_global::<Layers>()
        .map(|layers| vec![layers.dialogs.clone().into()])
        .unwrap_or_default()
}

/// Shows `dialog` in place of any open one. Focus returns where it was once it closes.
pub fn open(dialog: AnyView, focus: &FocusHandle, window: &mut Window, cx: &mut App) {
    let Some(host) = cx.try_global::<Layers>().map(|l| l.dialogs.clone()) else {
        return;
    };
    let restore = window.focused(cx);
    // Focus leaves the details popover for the dialog, which closes it as on the web.
    let stores = crate::state::Stores::get(cx);
    let key = stores.nav.read(cx).view().panel_key();
    if stores.layout.read(cx).details_open(&key, false) {
        stores.layout.update(cx, |layout, cx| {
            layout.set_details_open(&key, false, false);
            cx.notify();
        });
    }
    host.update(cx, |host, cx| {
        if host.dialog.is_none() {
            host.restore = restore;
        }
        host.dialog = Some(dialog);
        cx.notify();
    });
    focus.focus(window, cx);
}

pub fn close(window: &mut Window, cx: &mut App) {
    let Some(host) = cx.try_global::<Layers>().map(|l| l.dialogs.clone()) else {
        return;
    };
    let restore = host.update(cx, |host, cx| {
        host.dialog = None;
        cx.notify();
        host.restore.take()
    });
    if let Some(focus) = restore {
        focus.focus(window, cx);
    }
}

pub struct DialogHost {
    dialog: Option<AnyView>,
    restore: Option<FocusHandle>,
}

/// Dialogs paint above the details popover (priority 1) and below popups, which open from
/// inside them (`POPUP_PRIORITY`), like gpui-base's own dialogs.
const DIALOG_PRIORITY: usize = 10;

impl Render for DialogHost {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        match &self.dialog {
            Some(dialog) => div().absolute().inset_0().child(
                deferred(div().absolute().inset_0().child(dialog.clone()))
                    .with_priority(DIALOG_PRIORITY),
            ),
            None => div(),
        }
    }
}
