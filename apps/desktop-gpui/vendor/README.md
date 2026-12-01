# Vendored GPUI crates

Copies of crates.io GPUI crates with the changes below, wired in with
`[patch.crates-io]` in `../Cargo.toml`. The `gpui-pre*` crates are version 0.3.14, the gpui-pre
snapshot of `zed@f126950`; `gpui-base` is gpui-kit's 0.11.0. Only what the build needs is kept:
examples, benches, tests, `Cargo.lock` and `Cargo.toml.orig` are removed, and the `[[example]]`,
`[[bench]]` and `[[test]]` tables with them. Otherwise each `Cargo.toml` is the published one.

To update, copy the new version from the registry, strip it the same way, and reapply the changes
below. Dropping a crate here is fine once upstream has the change.

## Backdrop blur

CSS `backdrop-filter: blur(r) saturate(s)`, which the web's glass surfaces use.

| Crate              | Change                                                                                                                                                                                                                                                                                                                                                                                                            |
| ------------------ | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `gpui-pre`         | `BackdropBlur` scene primitive, drawn after everything sharing its draw order and splitting layers like native views (`scene.rs`). `Window::paint_backdrop_blur`, and drop shadows clipped to outside the element for blurred elements, as CSS clips box shadows (`window.rs`). `Style::backdrop_blur`/`backdrop_saturation` with `Styled::backdrop_blur(px)`/`backdrop_saturate(f32)` (`style.rs`, `styled.rs`). |
| `gpui-pre-wgpu`    | Linux, and the web: `backdrop_blur.rs`/`.wgsl`, called from `wgpu_renderer.rs`. Surfaces are configured with `COPY_SRC` when they support it.                                                                                                                                                                                                                                                                     |
| `gpui-pre-apple`   | macOS: `backdrop_blur.rs`/`.metal`, called from `metal_renderer.rs`. The shaders are their own library, compiled on the first blur, so a failure only disables blurs.                                                                                                                                                                                                                                             |
| `gpui-pre-windows` | Windows: `directx_renderer/backdrop_blur.rs` and the end of `shaders.hlsl`; `build.rs` compiles the four new modules.                                                                                                                                                                                                                                                                                             |

Each renderer ends its pass at a blur, copies the blur's bounds out of the target (or, where the
target can't be copied from, draws the frame offscreen), averages it down to the lowest resolution
that keeps the Gaussian at least three texels wide, blurs it horizontally and vertically while
mirroring it at the bounds' edges, as Chromium does, and draws it back within the rounded bounds
before resuming. Frames without a blur take the old path, and blur textures are released on the
first frame without one. The math shared by the renderers is on `BackdropBlur`.

## Hover under a still pointer

| Crate      | Change                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                 |
| ---------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| `gpui-pre` | An element's stored hover state, which layout reads, only changed on a mouse move, while paint reads the frame's hit test. An element appearing under a still pointer painted its hover fill with unhovered text, and the next move away matched the stale state and never redrew, so the fill stuck. `Interactivity::paint_mouse_listeners` now stores the hit test for `hover` and `group_hover` and asks for one more frame when it changed (`elements/div.rs`), as browsers re-hover after layout. |

Layout only sees a group's hover through the hovering element's own state, so a `group_hover` that
changes text color or size needs an element with an `id`.

## Page zoom

The web's Interface size sets the root font size, and almost every size in it is in rems. The
native UI is in pixels, so the window zooms instead, as a browser page does.

| Crate      | Change                                                                                                                                                                                                                                                                                                                                                                                                                                                                     |
| ---------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `gpui-pre` | `Window::zoom`/`set_zoom` (`window.rs`): the scale factor is the display's times the zoom, and the viewport, the pointer position and every platform input event (`PlatformInput::unzoomed`, `interactive.rs`) shrink by it, while what GPUI hands the platform in window coordinates (window menu position, input region, client inset, resize, IME bounds in `platform.rs`) grows by it. Accessibility bounds, which GPUI reports in device pixels, follow on their own. |

## Demand-driven frames

| Crate            | Change                                                                                                                                                                                                                          |
| ---------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `gpui-pre-linux` | X11 ran a refresh timer per visible window. `FrameSchedule` in `x11/client.rs` now stops it after a refresh in which GPUI neither drew nor asked for another frame, and the window's `frame_waker`/`schedule_frame` restart it. |
| `gpui-pre-macos` | macOS 14+ already paused its `CAMetalDisplayLink` when idle. Before macOS 14, a window's `CVDisplayLink` ticks now skip the main thread the same way (`DisplayLinkFrames` in `display_link.rs`).                                |

Wayland was already demand-driven. Windows still invalidates every window on each vsync.

## Keeping rows in place above an insertion

| Crate      | Change                                                                                                                                                                                                                                                                                                                                                                                                                                                |
| ---------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `gpui-pre` | `ListState::scroll_to_item_end(ix, visible)` anchors the list in item `ix` so its last `visible` pixels show at the top once it is measured (`PendingScroll::End` in `elements/list.rs`). The timeline uses it when older turns load above the rows in view, as the web's list keeps its first visible row (`maintainVisibleContentPosition`); the inserted rows are not measured yet, so the offset can only be taken from the end of the row above. |

## Block gaps in the code editor

The web's file comments are Pierre annotation rows between code lines, pushing the code below
them down. gpui-base's editor laid every row `line_height` below the last, so an application could
only float its element over the following lines, a frame behind while scrolling.

| Crate       | Change                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                                              |
| ----------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `gpui-base` | `EditorState::set_block_gaps` reserves a height after buffer lines, and `block_gap_bounds` reports where the latest prepaint put each gap in view (`editor/mod.rs`). Prepaint places the gaps after their lines' last display rows (`GapRows` in `base/layout.rs`, skipping folded lines), and `LastLayout::local_row_y`/`display_row_y` add the gaps above a row, so text, line numbers, carets, selections, decorations and hit-testing follow. The visible range, the scroll height and both reveals count them (`base/element.rs`, `base/state.rs`). Range paths split at a gap, and a press in one is ignored. |

Gaps live in display-row space: Up and Down move by display rows, so they step over a gap without
any change. Page Up and Down count the gaps in view, so a page is a screen high, and a drag into a
gap ends on the gap's line. An editor without gaps holds no rows and maps every row as before. The application
prepaints the editor itself and then its own rows at `block_gap_bounds`, so they move with the code
in the same frame.
