//! Screenshots (`PreviewView`'s `handleCapture` and `Manager.ts`'s `captureScreenshot`): the
//! page's capture saved under the state directory's `browser-artifacts`, then a toast to copy
//! or reveal it.

use crate::model::browser as model;
use crate::model::toast::{Toast, ToastAction, ToastId};
use crate::state::Stores;
use gpui_kit::*;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::Duration;

/// How long "Copied!" shows before the button reads as before.
const COPIED_FOR: Duration = Duration::from_secs(2);

/// `browserArtifactsDir`: `<T3 home>/userdata/browser-artifacts`, as the desktop app keeps it.
pub fn artifacts_dir() -> Option<PathBuf> {
    let home = std::env::var_os("T3CODE_HOME")
        .map(PathBuf::from)
        .or_else(|| dirs::home_dir().map(|home| home.join(".t3")))?;
    Some(home.join("userdata").join("browser-artifacts"))
}

/// `revealInFileExplorerLabel`.
pub fn reveal_label() -> String {
    crate::i18n::t(if cfg!(target_os = "macos") {
        "Reveal in Finder"
    } else if cfg!(target_os = "windows") {
        "Reveal in File Explorer"
    } else {
        "Reveal in Files"
    })
}

/// Writes the capture off the UI thread, then shows where it went.
pub fn save_screenshot(stores: &Stores, thread_id: String, page_url: String, png: Vec<u8>, cx: &mut App) {
    let stores = stores.clone();
    let millis = chrono::Utc::now().timestamp_millis();
    let uuid = uuid::Uuid::new_v4().to_string();
    let png: Arc<[u8]> = Arc::from(png);
    let bytes = png.clone();
    let write = cx.background_executor().spawn(async move {
        let dir = artifacts_dir().ok_or_else(|| "No home directory.".to_owned())?;
        std::fs::create_dir_all(&dir).map_err(|error| error.to_string())?;
        let path = dir.join(format!("{}.png", model::screenshot_id(&page_url, millis, &uuid)));
        std::fs::write(&path, &bytes).map_err(|error| error.to_string())?;
        Ok::<_, String>(path)
    });
    cx.spawn(async move |cx| {
        let written = write.await;
        cx.update(|cx| match written {
            Ok(path) => {
                let state = Rc::new(ScreenshotToast {
                    stores: stores.clone(),
                    thread_id,
                    path,
                    png,
                    id: std::cell::Cell::new(0),
                    image_copied: std::cell::Cell::new(false),
                    path_copied: std::cell::Cell::new(false),
                });
                let id = stores.show_toast(state.toast(), cx);
                state.id.set(id);
            }
            Err(error) => {
                stores.show_toast(
                    Toast::error(crate::i18n::t("Unable to capture screenshot")).error_description(error),
                    cx,
                );
            }
        });
    })
    .detach();
}

struct ScreenshotToast {
    stores: Stores,
    thread_id: String,
    path: PathBuf,
    png: Arc<[u8]>,
    id: std::cell::Cell<ToastId>,
    image_copied: std::cell::Cell<bool>,
    path_copied: std::cell::Cell<bool>,
}

impl ScreenshotToast {
    /// `updateScreenshotToast`.
    fn toast(self: &Rc<Self>) -> Toast {
        let toast = Toast::success(crate::i18n::t("Screenshot saved"));
        let action = |run: fn(&Rc<Self>, &mut App)| -> ToastAction {
            let this = self.clone();
            Rc::new(move |_, _, cx| run(&this, cx))
        };
        let image_label = crate::i18n::t(if self.image_copied.get() { "Copied!" } else { "Copy image" });
        let path_label = crate::i18n::t(if self.path_copied.get() { "Copied!" } else { "Copy path" });
        let mut toast = toast
            .stacked()
            .thread(self.thread_id.clone())
            .extra_action(path_label, (!self.path_copied.get()).then(|| action(Self::copy_path)))
            .extra_action(reveal_label(), Some(action(Self::reveal)));
        if self.image_copied.get() {
            toast = toast.action(image_label, |_, _, _| {});
        } else {
            let copy = action(Self::copy_image);
            toast = toast.action(image_label, move |id, window, cx| copy(id, window, cx));
        }
        toast
    }

    fn refresh(self: &Rc<Self>, cx: &mut App) {
        let toast = self.toast();
        let id = self.id.get();
        self.stores.toasts.update(cx, |store, cx| store.update(id, toast, cx));
    }

    /// "Copied!" for two seconds, then the button again.
    fn flash(self: &Rc<Self>, flag: fn(&Self) -> &std::cell::Cell<bool>, cx: &mut App) {
        flag(self).set(true);
        self.refresh(cx);
        let this = self.clone();
        cx.spawn(async move |cx| {
            cx.background_executor().timer(COPIED_FOR).await;
            cx.update(|cx| {
                flag(&this).set(false);
                this.refresh(cx);
            });
        })
        .detach();
    }

    fn copy_image(self: &Rc<Self>, cx: &mut App) {
        let image = Image::from_bytes(ImageFormat::Png, self.png.to_vec());
        cx.write_to_clipboard(ClipboardItem::new_image(&image));
        self.flash(|this| &this.image_copied, cx);
    }

    fn copy_path(self: &Rc<Self>, cx: &mut App) {
        cx.write_to_clipboard(ClipboardItem::new_string(self.path.display().to_string()));
        self.flash(|this| &this.path_copied, cx);
    }

    fn reveal(self: &Rc<Self>, cx: &mut App) {
        cx.reveal_path(&self.path);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn artifacts_live_under_the_state_directory() {
        let dir = super::artifacts_dir().unwrap();
        assert!(dir.ends_with("userdata/browser-artifacts"));
    }
}
