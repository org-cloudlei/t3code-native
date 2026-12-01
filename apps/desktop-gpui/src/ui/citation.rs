//! Citing assistant text: the "Cite" button over a selection in a response
//! (`chat/AssistantSelectionToolbar.tsx`, `lib/assistantTextSelection.ts`), and going to a quoted
//! response from its card or chip (`assistantCitationNavigation`, `AssistantCitationSource`),
//! which marks the quote for a few seconds.

use crate::i18n::t;
use crate::model::prompt;
use crate::state::{Route, Stores};
use crate::ui::markdown::{self, Citation, Painted};
use crate::ui::widgets::Typography;
use gpui_kit::component::ActiveTheme;
use gpui_kit::prelude::FluentBuilder;
use gpui_kit::*;
use std::ops::Range;
use std::time::Duration;

/// `ASSISTANT_CITATION_MAX_TEXT_LENGTH`, in UTF-16 units.
pub const MAX_TEXT_UNITS: usize = 8_000;
/// `CITATION_HIGHLIGHT_TOTAL_MS`: how long a revealed quote stays marked.
const HIGHLIGHT: Duration = Duration::from_millis(3_000);
/// `CITATION_HIGHLIGHT_PEAK` of `--primary`.
const HIGHLIGHT_OPACITY: f32 = 0.45;
const CHIP: char = '\u{fffc}';

/// A message the timeline draws, as the citation of its text would name it.
#[derive(Clone, Debug)]
pub struct Source {
    /// The markdown's id (`msg-<item>`).
    pub entry: String,
    /// `None` for text that is not a response's, such as a user message.
    pub message: Option<(String, String, String)>,
}

/// A message's flows joined as `readAssistantText` reads the response: one line break between
/// blocks, chip icons left out.
struct Stream {
    text: String,
    /// Each flow's order, where its text starts in `text`, and its own text.
    flows: Vec<(u32, usize, SharedString)>,
}

impl Stream {
    fn new(painted: &Painted) -> Self {
        let mut flows = painted.flows.clone();
        flows.sort_by_key(|(order, _)| *order);
        flows.dedup_by_key(|(order, _)| *order);
        let mut text = String::new();
        let mut out = Vec::new();
        for (order, flow) in flows {
            if !text.is_empty() {
                text.push('\n');
            }
            out.push((order, text.len(), flow.clone()));
            text.extend(flow.chars().filter(|c| *c != CHIP));
        }
        Self { text, flows: out }
    }

    /// Where byte `offset` of flow `order` falls in the stream.
    fn stream_offset(&self, order: u32, offset: usize) -> Option<usize> {
        let (_, start, flow) = self.flows.iter().find(|(o, ..)| *o == order)?;
        let chips = flow[..offset.min(flow.len())].matches(CHIP).count();
        Some(start + offset - chips * CHIP.len_utf8())
    }

    /// The flows' byte ranges a stream range covers.
    fn flow_ranges(&self, range: Range<usize>) -> Vec<(u32, Range<usize>)> {
        let mut out = Vec::new();
        for (order, start, flow) in &self.flows {
            let clean_len = flow.len() - flow.matches(CHIP).count() * CHIP.len_utf8();
            let (from, to) = (range.start.max(*start), range.end.min(start + clean_len));
            if from >= to {
                continue;
            }
            let original = |clean: usize| {
                let mut seen = 0;
                for (index, c) in flow.char_indices() {
                    if seen >= clean {
                        return index;
                    }
                    if c != CHIP {
                        seen += c.len_utf8();
                    }
                }
                flow.len()
            };
            out.push((*order, original(from - start)..original(to - start)));
        }
        out
    }
}

fn utf16_offset(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].encode_utf16().count()
}

fn byte_offset(text: &str, units: usize) -> usize {
    let mut count = 0;
    for (index, c) in text.char_indices() {
        if count >= units {
            return index;
        }
        count += c.len_utf16();
    }
    text.len()
}

/// The selection, as one response's citation and where its last line ends.
#[derive(Clone)]
struct Captured {
    citation: Citation,
    entry: String,
    last_line: Bounds<Pixels>,
    lines: Vec<Bounds<Pixels>>,
}

/// `captureAssistantTextSelection` over what the last frame painted: a selection inside one
/// response and nothing else.
fn capture(sources: &[Source]) -> Option<Captured> {
    let mut found: Option<(Source, Painted)> = None;
    for source in sources {
        let Some(painted) = markdown::painted(&source.entry) else {
            continue;
        };
        if painted.selected.is_empty() {
            continue;
        }
        if found.is_some() {
            return None;
        }
        found = Some((source.clone(), painted));
    }
    let (source, painted) = found?;
    let (environment_id, thread_id, message_id) = source.message.clone()?;
    let stream = Stream::new(&painted);
    let mut selected = painted.selected.clone();
    selected.sort_by_key(|(order, ..)| *order);
    let (first_order, first_range, _) = selected.first()?;
    let (last_order, last_range, _) = selected.last()?;
    let raw_start = stream.stream_offset(*first_order, first_range.start)?;
    let raw_end = stream.stream_offset(*last_order, last_range.end)?;
    let selector = prompt::text_selection(
        &stream.text,
        utf16_offset(&stream.text, raw_start),
        utf16_offset(&stream.text, raw_end),
    )?;
    let mut value = selector;
    value["environmentId"] = environment_id.into();
    value["threadId"] = thread_id.into();
    value["messageId"] = message_id.into();
    let citation = Citation::from_value(&value)?;
    let lines: Vec<Bounds<Pixels>> = selected
        .iter()
        .flat_map(|(_, _, rects)| rects.iter().copied())
        .collect();
    let last_line = *lines.last()?;
    Some(Captured {
        citation,
        entry: source.entry,
        last_line,
        lines,
    })
}

/// `resolveSelectionActionPosition`: at the pointer when it is on the text, else under the
/// selection's last line, inside the timeline and the window.
fn position(
    bounds: Bounds<Pixels>,
    last_line: Bounds<Pixels>,
    pointer: Option<Point<Pixels>>,
    viewport: Size<Pixels>,
) -> Point<Pixels> {
    let preferred = pointer.unwrap_or(point(last_line.right(), last_line.bottom() + px(4.)));
    point(
        px(8.).max(
            preferred
                .x
                .max(bounds.left())
                .min(bounds.right())
                .min(viewport.width - px(8.)),
        ),
        px(8.).max(
            preferred
                .y
                .max(bounds.top())
                .min(bounds.bottom())
                .min(viewport.height - px(8.)),
        ),
    )
}

/// The "Cite" button's state.
#[derive(Default)]
pub struct Toolbar {
    shown: Option<(Captured, Point<Pixels>)>,
    /// Where the button was drawn.
    drawn: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
}

impl Toolbar {
    /// After a selection gesture in the timeline ends: offers to cite it when it lies in one
    /// response.
    pub fn selection_ended(
        &mut self,
        sources: &[Source],
        pointer: Option<Point<Pixels>>,
        timeline: Bounds<Pixels>,
        window: &Window,
    ) {
        self.shown = capture(sources).and_then(|captured| {
            let visible = captured.lines.iter().any(|line| line.intersects(&timeline));
            if !visible {
                return None;
            }
            let on_text = pointer.filter(|pointer| {
                captured.lines.iter().any(|line| {
                    pointer.x >= line.left() - px(8.)
                        && pointer.x <= line.right() + px(8.)
                        && pointer.y >= line.top() - px(8.)
                        && pointer.y <= line.bottom() + px(8.)
                })
            });
            let at = position(timeline, captured.last_line, on_text, window.viewport_size());
            Some((captured, at))
        });
    }

    pub fn dismiss(&mut self) -> bool {
        self.shown.take().is_some()
    }

    /// Whether `position` is on the button, as the last frame placed it.
    fn contains(&self, position: Point<Pixels>) -> bool {
        self.shown.is_some() && self.drawn.get().contains(&position)
    }

    /// The button, at its place in the window; `on_cite` gets the citation, the source's last
    /// line (to anchor its comment editor) and the markdown it came from.
    pub fn render(
        &self,
        on_cite: impl Fn(Citation, Bounds<Pixels>, String, &mut Window, &mut App) + 'static,
        on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        let (captured, at) = self.shown.clone()?;
        let too_long = captured.citation.text.encode_utf16().count() > MAX_TEXT_UNITS;
        let theme = cx.theme();
        let viewport = window.viewport_size();
        // The button's own size, which `useLayoutEffect` clamps inside the window by.
        let width = px(if too_long { 140. } else { 62. });
        let left = at.x.min(viewport.width - width - px(8.)).max(px(8.));
        let top = at.y.min(viewport.height - px(32.)).max(px(8.));
        self.drawn
            .set(Bounds::new(point(left, top), size(width, px(24.))));
        let border = theme.border.opacity(0.6);
        let hover_border = theme.border;
        let button = div()
            .id("cite-selection")
            .h(px(24.))
            .px(px(7.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded_full()
            .border_1()
            .border_color(border)
            .map(|d| crate::ui::popup::dialog_glass(d, cx))
            .text_color(theme.foreground)
            .tw_xs()
            .font_weight(FontWeight::MEDIUM)
            .when(too_long, |d| d.opacity(0.64))
            .when(!too_long, |d| {
                d.cursor_pointer().hover(move |s| s.border_color(hover_border))
            })
            .child(
                crate::ui::widgets::lucide(gpui_kit::assets::IconName::Quote)
                    .size(px(14.))
                    .text_color(theme.muted_foreground),
            )
            .child(if too_long {
                t("Shorten selection")
            } else {
                crate::i18n::t_ctx("Cite", "verb, button that quotes the selected text")
            })
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .on_click(move |_, window, cx| {
                cx.stop_propagation();
                if too_long {
                    return;
                }
                gpui_kit::base::TextSelection::clear(window, cx);
                on_cite(
                    captured.citation.clone(),
                    captured.last_line,
                    captured.entry.clone(),
                    window,
                    cx,
                );
                on_dismiss(window, cx);
            });
        Some(
            deferred(
                anchored()
                    .position(point(left, top))
                    .snap_to_window()
                    .child(button),
            )
            .with_priority(2)
            .into_any_element(),
        )
    }
}

/// How far a revealed quote has come into view.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Stage {
    /// Its row is scrolled to.
    Jump,
    /// Its row painted; the quote gets its mark.
    Mark,
    /// The mark painted; it moves to near the top.
    Place,
}

/// A timeline's citation state: the Cite button over its selection, and a quote being brought
/// into view.
#[derive(Default)]
pub struct Timeline {
    toolbar: Toolbar,
    /// The list's window bounds, as the last frame laid it out.
    bounds: std::rc::Rc<std::cell::Cell<Bounds<Pixels>>>,
    /// A press went down in the list, so its release may end a selection.
    armed: bool,
    /// Bumped by each scroll, so only the last one's settle restores the button.
    scrolls: u64,
    restore: bool,
    revealing: Option<(Citation, Stage, u8)>,
}

/// `SELECTION_SCROLL_SETTLE_MS`.
pub const SCROLL_SETTLE: Duration = Duration::from_millis(150);

impl Timeline {
    /// An invisible child that records the list's bounds.
    pub fn probe(&self) -> impl IntoElement + use<> {
        let bounds = self.bounds.clone();
        canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {})
            .absolute()
            .inset_0()
    }

    /// A press anywhere but on the button dismisses it; a primary one in the list may start a
    /// selection.
    pub fn pressed(&mut self, position: Point<Pixels>, primary: bool) -> bool {
        if self.toolbar.contains(position) {
            return false;
        }
        self.armed = primary && self.bounds.get().contains(&position);
        self.toolbar.dismiss()
    }

    /// The release that may end a selection: the button shows once the frame it lands in has
    /// painted the selection.
    pub fn released(&mut self) -> bool {
        std::mem::take(&mut self.armed)
    }

    pub fn show(&mut self, sources: &[Source], pointer: Option<Point<Pixels>>, window: &Window) {
        self.toolbar
            .selection_ended(sources, pointer, self.bounds.get(), window);
    }

    pub fn dismiss(&mut self) -> bool {
        self.toolbar.dismiss()
    }

    /// A scroll hides the button. Returns the scroll's number while the button should come back
    /// where the selection went once scrolling settles (`restoreAfterScroll`).
    pub fn scrolled(&mut self) -> Option<u64> {
        if !self.toolbar.dismiss() && !self.restore {
            return None;
        }
        self.scrolls += 1;
        self.restore = true;
        Some(self.scrolls)
    }

    /// Whether scroll number `scroll` was the last, so the button comes back.
    pub fn settled(&mut self, scroll: u64) -> bool {
        let last = self.restore && self.scrolls == scroll;
        if last {
            self.restore = false;
        }
        last
    }

    pub fn render(
        &self,
        on_cite: impl Fn(Citation, Bounds<Pixels>, String, &mut Window, &mut App) + 'static,
        on_dismiss: impl Fn(&mut Window, &mut App) + 'static,
        window: &Window,
        cx: &App,
    ) -> Option<AnyElement> {
        self.toolbar.render(on_cite, on_dismiss, window, cx)
    }

    pub fn start_reveal(&mut self, citation: Citation) {
        self.revealing = Some((citation, Stage::Jump, 0));
    }

    /// Gives up bringing the quote into view.
    pub fn cancel_reveal(&mut self) {
        self.revealing = None;
    }

    /// The message a quote being revealed is in.
    pub fn revealing(&self) -> Option<&str> {
        self.revealing.as_ref().map(|(c, ..)| c.message_id.as_str())
    }

    /// One step of bringing the quote into view (`observeAssistantCitationSource`): `row` is
    /// its message's row, `entry` its markdown, `laid_out` whether the row was laid out last
    /// frame. Returns the scroll the list should make, and whether another frame is needed.
    pub fn step_reveal(
        &mut self,
        row: Option<usize>,
        entry: Option<&str>,
        laid_out: bool,
        view: EntityId,
        window: &mut Window,
        cx: &mut App,
    ) -> (Option<Reveal>, bool) {
        let Some((citation, stage, attempts)) = self.revealing.take() else {
            return (None, false);
        };
        let (Some(row), Some(entry)) = (row, entry) else {
            Stores::get(cx).show_toast(
                crate::state::Toast::warning(t("Could not open the cited response"))
                    .description(t("Click the citation to try again.")),
                cx,
            );
            return (None, false);
        };
        if attempts > 12 {
            return (None, false);
        }
        match stage {
            Stage::Jump => {
                self.revealing = Some((citation, Stage::Mark, 0));
                (Some(Reveal::Row(row)), true)
            }
            Stage::Mark if !laid_out => {
                self.revealing = Some((citation, Stage::Mark, attempts + 1));
                (Some(Reveal::Row(row)), true)
            }
            Stage::Mark => match locate(entry, &citation) {
                Some(ranges) => {
                    mark(entry, ranges, view, window, cx);
                    self.revealing = Some((citation, Stage::Place, 0));
                    (None, true)
                }
                None => {
                    Stores::get(cx).show_toast(
                        crate::state::Toast::warning(t("The quoted text has changed"))
                            .description(t("Showing the source response. The saved quote is unchanged.")),
                        cx,
                    );
                    (None, false)
                }
            },
            Stage::Place => {
                let top = markdown::painted(entry).and_then(|p| p.highlight_top);
                let Some(top) = top else {
                    self.revealing = Some((citation, Stage::Place, attempts + 1));
                    return (None, true);
                };
                let bounds = self.bounds.get();
                let margin = px(120.).min(bounds.size.height / 3.);
                (Some(Reveal::By(top - bounds.top() - margin)), false)
            }
        }
    }
}

/// How the timeline moves to a quote.
pub enum Reveal {
    /// Bring the row to the top.
    Row(usize),
    /// Scroll by this much.
    By(Pixels),
}

/// The environment this client serves, which citations name.
pub fn environment_id(cx: &App) -> String {
    Stores::get(cx)
        .config
        .read(cx)
        .config
        .raw
        .pointer("/environment/environmentId")
        .and_then(serde_json::Value::as_str)
        .unwrap_or_default()
        .to_owned()
}

/// A quote the timeline should bring into view and mark, once its thread shows.
struct PendingReveal {
    citation: Citation,
}

impl Global for PendingReveal {}

/// `assistantCitationNavigation`: opens the quoted response's thread and marks the quote there.
pub fn reveal(citation: &Citation, window: &mut Window, cx: &mut App) {
    let stores = Stores::get(cx);
    let shell = &stores.shell.read(cx).shell;
    let Some(thread) = shell.thread(&citation.thread_id) else {
        stores.show_toast(
            crate::state::Toast::warning(t("Could not open the cited response"))
                .description(t("Click the citation to try again.")),
            cx,
        );
        return;
    };
    // Side chat quotes open on their parent thread, where the side chat is a tab.
    let route_thread = thread
        .side_chat_parent()
        .map(str::to_owned)
        .unwrap_or_else(|| citation.thread_id.clone());
    cx.set_global(PendingReveal {
        citation: citation.clone(),
    });
    stores.navigate(Route::Thread(route_thread), cx);
    window.refresh();
}

/// The quote waiting to be revealed in `thread_id`, taken once its timeline handles it.
pub fn take_reveal(thread_id: &str, cx: &mut App) -> Option<Citation> {
    let pending = cx.try_global::<PendingReveal>()?;
    if pending.citation.thread_id != thread_id {
        return None;
    }
    let citation = pending.citation.clone();
    cx.remove_global::<PendingReveal>();
    Some(citation)
}

/// Where a quote sits in the message under `entry`, as flow ranges, from its last painted frame.
pub fn locate(entry: &str, citation: &Citation) -> Option<Vec<(u32, Range<usize>)>> {
    let painted = markdown::painted(entry)?;
    let stream = Stream::new(&painted);
    let (start, end) = prompt::find_quote(
        &stream.text,
        &citation.text,
        &citation.prefix,
        &citation.suffix,
        citation.start as usize,
        citation.end as usize,
    )?;
    let raw = |normalized| byte_offset(&stream.text, prompt::raw_offset(&stream.text, normalized));
    let ranges = stream.flow_ranges(raw(start)..raw(end));
    (!ranges.is_empty()).then_some(ranges)
}

/// Marks a located quote, and clears the mark after `HIGHLIGHT`.
pub fn mark(entry: &str, ranges: Vec<(u32, Range<usize>)>, view: EntityId, window: &mut Window, cx: &mut App) {
    let color = cx.theme().primary.opacity(HIGHLIGHT_OPACITY);
    markdown::set_highlight(entry, Some((ranges, color)));
    cx.notify(view);
    let entry = entry.to_owned();
    window
        .spawn(cx, async move |cx| {
            cx.background_executor().timer(HIGHLIGHT).await;
            markdown::set_highlight(&entry, None);
            let _ = cx.update(|_, cx| cx.notify(view));
        })
        .detach();
}

/// Marks the passage a comment is being written for (`t3-assistant-citation-comment`), until
/// `clear_comment_mark`.
pub fn mark_for_comment(entry: &str, citation: &Citation, cx: &App) {
    if let Some(ranges) = locate(entry, citation) {
        let color = cx.theme().primary.opacity(HIGHLIGHT_OPACITY);
        markdown::set_highlight(entry, Some((ranges, color)));
    }
}

pub fn clear_comment_mark(entry: &str) {
    markdown::set_highlight(entry, None);
}

#[cfg(test)]
mod tests {
    use super::{Stream, position};
    use crate::ui::markdown::Painted;
    use gpui_kit::{Bounds, point, px, size};

    #[test]
    fn the_stream_reads_blocks_as_lines_without_chip_icons() {
        let painted = Painted {
            flows: vec![
                (1, "Edit \u{fffc}math.ts now".into()),
                (0, "Done".into()),
            ],
            selected: vec![],
            highlight_top: None,
        };
        let stream = Stream::new(&painted);
        assert_eq!(stream.text, "Done\nEdit math.ts now");
        let at = stream.stream_offset(1, "Edit \u{fffc}math".len()).unwrap();
        assert_eq!(&stream.text[..at], "Done\nEdit math");
        let ranges = stream.flow_ranges(2..at);
        assert_eq!(ranges[0], (0, 2..4));
        assert_eq!(ranges[1], (1, 0.."Edit \u{fffc}math".len()));
    }

    #[test]
    fn the_button_sits_under_the_last_line_inside_the_timeline() {
        let timeline = Bounds::new(point(px(100.), px(50.)), size(px(600.), px(500.)));
        let line = Bounds::new(point(px(200.), px(300.)), size(px(120.), px(20.)));
        let at = position(timeline, line, None, size(px(1000.), px(800.)));
        assert_eq!(at, point(px(320.), px(324.)));
        let at = position(timeline, line, Some(point(px(900.), px(10.))), size(px(1000.), px(800.)));
        assert_eq!(at, point(px(700.), px(50.)));
    }
}
