//! `ProviderAuthTerminal.tsx`: a sign-in flow's terminal interaction. The provider's output
//! arrives in the auth state and keystrokes go back as `terminal` responses, so this is a
//! screen fed from that output rather than a PTY session; it draws like the terminal drawer.

use crate::ui::terminal::grid::{self, CellMetrics, Colors, CursorState, Fonts};
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use serde_json::{Value, json};
use std::cell::Cell;
use std::rc::Rc;

/// Sends one `terminal` response (`{type: "terminal", data, binary?, size?}`).
pub type Respond = Rc<dyn Fn(Value, &mut App)>;

#[derive(Clone)]
struct Setup {
    fonts: Fonts,
    metrics: CellMetrics,
    baseline_shift: f32,
}

pub struct AuthTerminal {
    parser: vt100::Parser,
    /// The output offset written so far (`written`).
    written: usize,
    respond: Respond,
    focus: FocusHandle,
    setup: Option<Setup>,
    /// The grid last reported to the provider.
    reported: Rc<Cell<Option<(u16, u16)>>>,
}

impl AuthTerminal {
    pub fn new(respond: Respond, cx: &mut Context<Self>) -> Self {
        Self {
            parser: vt100::Parser::new(24, 80, 0),
            written: 0,
            respond,
            focus: cx.focus_handle(),
            setup: None,
            reported: Rc::new(Cell::new(None)),
        }
    }

    /// Writes the new part of `output` (the interaction's last 16 KiB), or replays it all
    /// when the offsets no longer line up.
    pub fn sync(&mut self, output: &str, offset: Option<usize>, cx: &mut Context<Self>) {
        let offset = offset.unwrap_or(output.len());
        if offset == self.written {
            return;
        }
        let delta = offset as i64 - self.written as i64;
        if delta > 0 && (delta as usize) <= output.len() {
            let start = output.len() - delta as usize;
            let start = (start..=output.len())
                .find(|i| output.is_char_boundary(*i))
                .unwrap_or(output.len());
            self.parser.process(&output.as_bytes()[start..]);
        } else {
            let (rows, cols) = self.parser.screen().size();
            self.parser = vt100::Parser::new(rows, cols, 0);
            self.parser.process(output.as_bytes());
        }
        self.written = offset;
        cx.notify();
    }

    fn setup(&mut self, window: &mut Window, cx: &App) -> Setup {
        if let Some(setup) = &self.setup {
            return setup.clone();
        }
        let installed = cx.text_system().all_font_names();
        let family: SharedString = grid::resolve_family(&installed)
            .map(SharedString::from)
            .unwrap_or_else(|| cx.theme().mono_font_family.clone());
        let fonts = Fonts::new(family, grid::installed_fallbacks(&installed));
        let size = px(grid::FONT_SIZE);
        let text = cx.text_system();
        let font_id = text.resolve_font(fonts.regular());
        let advance = text
            .advance(font_id, size, 'M')
            .map(|advance| f32::from(advance.width))
            .unwrap_or(grid::FONT_SIZE * 0.6);
        let sample = window.text_system().shape_line(
            "M".into(),
            size,
            &[TextRun {
                len: 1,
                font: fonts.regular().clone(),
                color: black(),
                background_color: None,
                underline: None,
                strikethrough: None,
            }],
            None,
        );
        let (ascent, descent) = (f32::from(sample.ascent), f32::from(sample.descent));
        let metrics = CellMetrics::new(
            grid::FONT_SIZE,
            advance,
            f32::from(text.cap_height(font_id, size)),
            descent,
        );
        let gpui_baseline = (metrics.height - ascent - descent) / 2. + ascent;
        let setup = Setup {
            fonts,
            metrics,
            baseline_shift: metrics.baseline - gpui_baseline,
        };
        self.setup = Some(setup.clone());
        setup
    }

    fn key_down(&mut self, event: &KeyDownEvent, _: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        // `beforeKey`: Tab leaves the terminal.
        if keystroke.key == "tab" || keystroke.modifiers.platform {
            return;
        }
        let application_cursor = self.parser.screen().application_cursor();
        if let Some(data) = grid::key_bytes(keystroke, application_cursor) {
            cx.stop_propagation();
            (self.respond)(json!({"type": "terminal", "data": data}), cx);
        }
    }
}

impl Render for AuthTerminal {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let theme = cx.theme().clone();
        let extra = crate::theme::extra(cx);
        let setup = self.setup(window, cx);
        let colors = Colors {
            foreground: extra.terminal_foreground,
            background: extra.terminal_background,
            cursor: extra.terminal_cursor,
            selection: extra.terminal_selection,
            ..Colors::new(theme.foreground, theme.background, theme.is_dark())
        };
        let focused = self.focus.is_focused(window);
        let view = cx.entity().downgrade();
        let reported = self.reported.clone();
        let respond = self.respond.clone();
        let painter = canvas(
            move |bounds, window, cx| {
                let metrics = setup.metrics;
                let measured =
                    metrics.grid(f32::from(bounds.size.width), f32::from(bounds.size.height));
                let frame = view
                    .update(cx, |this, _| {
                        let (rows, cols) = this.parser.screen().size();
                        if (rows, cols) != measured {
                            this.parser.set_size(measured.0, measured.1);
                        }
                        grid::frame(
                            this.parser.screen(),
                            &colors,
                            0,
                            None,
                            if focused {
                                CursorState::Block
                            } else {
                                CursorState::Hollow
                            },
                        )
                    })
                    .ok()?;
                if reported.get() != Some(measured) {
                    reported.set(Some(measured));
                    let size = json!({"type": "terminal", "data": "", "size": {"cols": measured.1, "rows": measured.0}});
                    let respond = respond.clone();
                    cx.defer(move |cx| respond(size, cx));
                }
                let layout = grid::Layout {
                    fonts: &setup.fonts,
                    metrics,
                    baseline_shift: setup.baseline_shift,
                    colors: &colors,
                    origin: point(
                        (bounds.origin.x + px(grid::PADDING)).round(),
                        (bounds.origin.y + px(grid::PADDING)).round(),
                    ),
                };
                Some(layout.lay_out(&frame, None, window))
            },
            |_, painted, window, cx| {
                if let Some(painted) = painted {
                    painted.paint(window, cx);
                }
            },
        )
        .size_full();
        div()
            .id("provider-auth-terminal")
            .relative()
            .h(px(256.))
            .w_full()
            .overflow_hidden()
            .rounded(px(6.))
            .border_1()
            .border_color(theme.border)
            .bg(colors.background)
            .track_focus(&self.focus)
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _, window, cx| {
                    this.focus.focus(window, cx);
                    cx.notify();
                }),
            )
            .on_key_down(cx.listener(Self::key_down))
            .when(focused, |d| d.border_color(theme.ring))
            .child(painter)
    }
}
