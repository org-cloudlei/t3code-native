//! One line of text with CSS `letter-spacing` (Tailwind `tracking-*`), which GPUI text lacks.
//! It takes the inherited text style, and like CSS adds the spacing after every character.

use gpui_kit::*;

/// `tracking-tight`.
pub const TIGHT: f32 = -0.025;

pub fn tracked(text: impl Into<SharedString>, em: f32) -> Tracked {
    Tracked {
        text: text.into(),
        em,
        underline_offset: px(2.),
    }
}

pub struct Tracked {
    text: SharedString,
    em: f32,
    underline_offset: Pixels,
}

impl Tracked {
    /// `underline-offset-*`, measured from the baseline. An inherited `underline()` draws it.
    pub fn underline_offset(mut self, offset: Pixels) -> Self {
        self.underline_offset = offset;
        self
    }
}

pub struct TrackedLayout {
    line: ShapedLine,
    spacing: Pixels,
    line_height: Pixels,
    color: Hsla,
    underline: Option<UnderlineStyle>,
}

impl Element for Tracked {
    type RequestLayoutState = TrackedLayout;
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, TrackedLayout) {
        let style = window.text_style();
        let rem = window.rem_size();
        let font_size = style.font_size.to_pixels(rem);
        let line_height = style.line_height_in_pixels(rem);
        let run = style.to_run(self.text.len());
        let line = window
            .text_system()
            .shape_line(self.text.clone(), font_size, &[run], None);
        let spacing = font_size * self.em;
        let width = line.width + spacing * self.text.chars().count() as f32;
        let layout_id = window.request_layout(
            Style {
                size: size(width.into(), line_height.into()),
                flex_shrink: 0.,
                ..Default::default()
            },
            [],
            cx,
        );
        (
            layout_id,
            TrackedLayout {
                line,
                spacing,
                line_height,
                color: style.color,
                underline: style.underline,
            },
        )
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _layout: &mut TrackedLayout,
        _window: &mut Window,
        _cx: &mut App,
    ) {
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        layout: &mut TrackedLayout,
        _prepaint: &mut (),
        window: &mut Window,
        _cx: &mut App,
    ) {
        let line = &layout.line;
        let padding_top = (layout.line_height - line.ascent - line.descent) / 2.;
        let baseline = bounds.origin.y + padding_top + line.ascent;
        let mut chars_before = 0;
        let mut counted_to = 0;
        for run in &line.runs {
            for glyph in &run.glyphs {
                if glyph.index >= counted_to {
                    chars_before += self.text[counted_to..glyph.index].chars().count();
                    counted_to = glyph.index;
                }
                let origin = point(
                    bounds.origin.x + glyph.position.x + layout.spacing * chars_before as f32,
                    baseline,
                );
                let _ = if glyph.is_emoji {
                    window.paint_emoji(origin, run.font_id, glyph.id, line.font_size)
                } else {
                    window.paint_glyph(origin, run.font_id, glyph.id, line.font_size, layout.color)
                };
            }
        }
        if let Some(underline) = layout.underline {
            let thickness = underline.thickness.max(px(1.));
            window.paint_quad(fill(
                Bounds::new(
                    point(bounds.origin.x, baseline + self.underline_offset),
                    size(bounds.size.width, thickness),
                ),
                underline.color.unwrap_or(layout.color),
            ));
        }
    }
}

/// The width `tracked` lays `text` out at.
pub fn width(text: &str, font: Font, font_size: Pixels, em: f32, window: &Window) -> Pixels {
    let run = TextRun {
        len: text.len(),
        font,
        color: Hsla::default(),
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let line = window
        .text_system()
        .shape_line(SharedString::from(text.to_owned()), font_size, &[run], None);
    line.width + font_size * em * text.chars().count() as f32
}
