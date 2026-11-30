//! A Linux build without the `linux-webview` feature: no WebKitGTK, so pages can't show.

use super::{Page, PageCommand, PageEvent, PageId, PageOptions};
use gpui_kit::*;

pub const UNAVAILABLE: Option<&str> =
    Some("This build of T3 Code was made without WebKitGTK, so it can't show web pages.");

pub struct Backend;

impl Backend {
    pub fn start(_: async_channel::Sender<(PageId, PageEvent)>) -> Result<Self, String> {
        Err(UNAVAILABLE.unwrap_or_default().to_owned())
    }

    pub fn create(
        &mut self,
        _: PageId,
        _: PageOptions,
        _: &mut Window,
        _: &mut App,
    ) -> Result<NativePage, String> {
        Err(UNAVAILABLE.unwrap_or_default().to_owned())
    }
}

pub struct NativePage;

impl NativePage {
    pub fn send(&self, _: PageCommand) {}
    pub fn focus(&self, _: &mut Window, _: &mut App) {}
    pub fn set_bounds(&self, _: Bounds<DevicePixels>) {}
    pub fn set_visible(&self, _: bool) {}
    pub fn element(&self, _: Page) -> AnyElement {
        div().into_any_element()
    }
}
