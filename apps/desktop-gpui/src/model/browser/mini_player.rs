//! The floating preview over the chat (`previewMiniPlayerLayout.ts`, `previewMiniPlayerGesture.ts`,
//! and the frame half of `chat/chatCanvasLayout.ts`).

use super::viewport::{Direction, Size, size};

pub const EDGE_GAP: f64 = 12.;
pub const CORNER_RADIUS: f64 = 12.;
const DEFAULT_BOX: Size = Size {
    width: 320.,
    height: 320.,
};
const MIN_SIZE: Size = Size {
    width: 240.,
    height: 150.,
};
const TAP_SLOP: f64 = 6.;
/// `resolveChatCanvasLayout`'s defaults.
const CANVAS_GAP: f64 = 12.;
const CANVAS_PADDING: f64 = 48.;
const MIN_CHAT_WIDTH: f64 = 640.;
const DETAILS_CARD_CLEARANCE: f64 = 32.;

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Frame {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Span {
    pub left: f64,
    pub right: f64,
}

#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Obstacles {
    /// The composer's span and height at the canvas's bottom.
    pub composer: Option<(Span, f64)>,
    /// The details card's span and bottom edge at the canvas's top.
    pub details_card: Option<(Span, f64)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Interaction {
    #[default]
    Drag,
    Resize,
}

/// `PreviewMiniPlayerState` without its source.
#[derive(Clone, Copy, Debug, PartialEq, Default)]
pub struct Placement {
    pub position: Option<Point>,
    pub width: Option<f64>,
    pub last: Interaction,
}

fn span_of(x: f64, width: f64) -> Span {
    Span {
        left: x,
        right: x + width,
    }
}

fn overlap(a: Span, b: Span) -> bool {
    a.left < b.right && a.right > b.left
}

fn floor_for(span: Span, container: Size, obstacles: &Obstacles) -> f64 {
    match obstacles.composer {
        Some((composer, height)) if overlap(span, composer) => container.height - height.max(0.),
        _ => container.height,
    }
}

fn ceiling_for(span: Span, obstacles: &Obstacles) -> f64 {
    match obstacles.details_card {
        Some((card, bottom)) if overlap(span, card) => bottom.max(0.),
        _ => 0.,
    }
}

fn available_area(container: Size, obstacles: &Obstacles, span: Option<Span>) -> Size {
    let height = match span {
        Some(span) => floor_for(span, container, obstacles) - ceiling_for(span, obstacles),
        None => container.height - obstacles.composer.map_or(0., |(_, h)| h.max(0.)),
    };
    size(container.width - EDGE_GAP * 2., height - EDGE_GAP * 2.)
}

fn minimum_width(source: Size) -> f64 {
    MIN_SIZE.width.max(MIN_SIZE.height * source.width / source.height)
}

fn fit_width(desired: f64, source: Size, max: Size, minimum: f64) -> Size {
    let ratio = source.width / source.height;
    let width = desired
        .max(minimum)
        .min(max.width.max(1.))
        .min((max.height * ratio).max(1.));
    size(width.round(), (width / ratio).round())
}

fn default_width(source: Size) -> f64 {
    DEFAULT_BOX
        .width
        .min(DEFAULT_BOX.height * source.width / source.height)
}

fn clamp_to_container(position: Point, container: Size, player: Size, minimum_x: f64) -> Point {
    Point {
        x: position
            .x
            .max(minimum_x)
            .max(EDGE_GAP)
            .min(EDGE_GAP.max(container.width - player.width - EDGE_GAP)),
        y: position
            .y
            .max(EDGE_GAP)
            .min(EDGE_GAP.max(container.height - player.height - EDGE_GAP)),
    }
}

fn overlaps_obstacle(position: Point, player: Size, container: Size, obstacles: &Obstacles) -> bool {
    let span = span_of(position.x, player.width);
    position.y + player.height > floor_for(span, container, obstacles)
        || position.y < ceiling_for(span, obstacles)
}

/// `clampPreviewMiniPlayerPosition`: inside the canvas, clear of the composer and details card,
/// moving beside one when that is nearer than above or below it.
pub fn clamp_position(
    position: Point,
    container: Size,
    player: Size,
    obstacles: &Obstacles,
    minimum_x: f64,
) -> Point {
    let inside = clamp_to_container(position, container, player, minimum_x);
    if !overlaps_obstacle(inside, player, container, obstacles) {
        return inside;
    }
    let gap = EDGE_GAP;
    let fit_rows = |x: f64| {
        let span = span_of(x, player.width);
        Point {
            x,
            y: (inside.y.min(floor_for(span, container, obstacles) - gap - player.height))
                .max(ceiling_for(span, obstacles) + gap)
                .max(gap)
                .min(container.height - gap - player.height),
        }
    };
    let fallback = fit_rows(inside.x);
    let span = span_of(inside.x, player.width);
    let beside: Vec<f64> = [obstacles.composer, obstacles.details_card]
        .into_iter()
        .flatten()
        .filter(|(obstacle, _)| overlap(span, *obstacle))
        .flat_map(|(obstacle, _)| [obstacle.left - gap - player.width, obstacle.right + gap])
        .collect();
    let mut best = fallback;
    let mut best_distance = if overlaps_obstacle(fallback, player, container, obstacles) {
        f64::INFINITY
    } else {
        (fallback.y - inside.y).abs()
    };
    for x in beside {
        let candidate = fit_rows(x);
        if clamp_to_container(candidate, container, player, minimum_x).x != x
            || overlaps_obstacle(candidate, player, container, obstacles)
        {
            continue;
        }
        let distance = (x - inside.x).abs() + (candidate.y - inside.y).abs();
        if distance < best_distance {
            best = candidate;
            best_distance = distance;
        }
    }
    best
}

fn frame_at(position: Point, player: Size) -> Frame {
    Frame {
        x: position.x,
        y: position.y,
        width: player.width,
        height: player.height,
    }
}

fn frame_size(frame: &Frame) -> Size {
    size(frame.width, frame.height)
}

/// `resolvePreviewMiniPlayerFrame`: clamped per layout, so a narrow canvas keeps the chosen width.
pub fn resolve_frame(
    width: Option<f64>,
    position: Option<Point>,
    source: Size,
    container: Size,
    obstacles: &Obstacles,
) -> Frame {
    let placed = position.zip(width);
    let area_obstacles = if placed.is_some() {
        Obstacles {
            composer: obstacles.composer,
            details_card: None,
        }
    } else {
        *obstacles
    };
    let span = placed.map(|(position, width)| {
        span_of(
            clamp_to_container(position, container, size(width, 0.), EDGE_GAP).x,
            width,
        )
    });
    let player = fit_width(
        width.unwrap_or_else(|| default_width(source)),
        source,
        available_area(container, &area_obstacles, span),
        width.unwrap_or_else(|| minimum_width(source)),
    );
    let anchored = position.unwrap_or(match obstacles.details_card {
        Some((card, bottom)) => Point {
            x: card.right - player.width,
            y: bottom + EDGE_GAP,
        },
        None => Point {
            x: container.width - EDGE_GAP - player.width,
            y: EDGE_GAP,
        },
    });
    frame_at(
        clamp_position(anchored, container, player, obstacles, EDGE_GAP),
        player,
    )
}

/// `resizePreviewMiniPlayer`: from a handle, at the source's shape.
pub fn resize(
    start: Frame,
    direction: Direction,
    delta: Point,
    source: Size,
    container: Size,
    obstacles: &Obstacles,
) -> Frame {
    let (east, west, north, south) = (
        direction.east(),
        direction.west(),
        direction.north(),
        direction.south(),
    );
    let right = start.x + start.width;
    let bottom = start.y + start.height;
    let span = span_of(start.x, start.width);
    let floor = floor_for(span, container, obstacles);
    let ceiling = ceiling_for(span, obstacles);
    let max = size(
        if west {
            right - EDGE_GAP
        } else if east {
            container.width - EDGE_GAP - start.x
        } else {
            container.width - EDGE_GAP * 2.
        },
        if north {
            bottom - ceiling - EDGE_GAP
        } else if south {
            floor - EDGE_GAP - start.y
        } else {
            floor - ceiling - EDGE_GAP * 2.
        },
    );
    let desired_width = start.width
        + if east {
            delta.x
        } else if west {
            -delta.x
        } else {
            0.
        };
    let desired_height = start.height
        + if south {
            delta.y
        } else if north {
            -delta.y
        } else {
            0.
        };
    let ratio = source.width / source.height;
    let horizontal = east || west;
    let vertical = north || south;
    let desired = if horizontal && vertical {
        (desired_width + desired_height / ratio) / (1. + 1. / ratio.powi(2))
    } else if horizontal {
        desired_width
    } else {
        desired_height * ratio
    };
    let player = fit_width(desired, source, max, start.width.min(minimum_width(source)));
    let position = clamp_position(
        Point {
            x: if west { right - player.width } else { start.x },
            y: if north { bottom - player.height } else { start.y },
        },
        container,
        player,
        obstacles,
        EDGE_GAP,
    );
    frame_at(position, player)
}

/// `PreviewMiniPlayerGesture`: a press on the handle (a drag) or a resize rail.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Gesture {
    pub pointer: Point,
    pub frame: Frame,
    pub direction: Option<Direction>,
    pub source: Size,
    pub moved: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Ignore,
    End,
    Move(Point),
    Resize(Frame),
}

/// `stepPreviewMiniPlayerGesture`.
pub fn step(gesture: &Gesture, pointer: Point, pressed: bool, container: Size) -> Step {
    if !pressed {
        return Step::End;
    }
    let delta = Point {
        x: pointer.x - gesture.pointer.x,
        y: pointer.y - gesture.pointer.y,
    };
    if !gesture.moved && delta.x.hypot(delta.y) < TAP_SLOP {
        return Step::Ignore;
    }
    match gesture.direction {
        None => Step::Move(clamp_position(
            Point {
                x: gesture.frame.x + delta.x,
                y: gesture.frame.y + delta.y,
            },
            container,
            frame_size(&gesture.frame),
            &Obstacles::default(),
            EDGE_GAP,
        )),
        Some(direction) => Step::Resize(resize(
            gesture.frame,
            direction,
            delta,
            gesture.source,
            container,
            &Obstacles::default(),
        )),
    }
}

/// `settlePreviewMiniPlayerResize`: the new shape, with the edges opposite the handle kept.
pub fn settle(frame: Frame, direction: Direction, held: Size, source: Size, container: Size) -> Option<Frame> {
    if held.width * source.height == source.width * held.height {
        return None;
    }
    Some(resize(
        frame,
        direction,
        Point { x: 0., y: 0. },
        source,
        container,
        &Obstacles::default(),
    ))
}

/// `resolvePreviewMiniPlayerSourceSize`: the page's CSS size at its zoom.
pub fn browser_source(viewport: Option<Size>, panel: Option<Size>, zoom: f64) -> Size {
    let zoom = if zoom.is_finite() && zoom > 0. { zoom } else { 1. };
    match viewport {
        Some(viewport) => size(viewport.width * zoom, viewport.height * zoom),
        None => panel.unwrap_or(size(1280., 800.)),
    }
}

/// `resolveDeviceMiniPlayerSourceSize`: the stream's screen in its orientation, or a phone's
/// shape until the stream reports one.
pub fn device_source(platform: &str, screen: Option<(Size, bool)>) -> Size {
    let Some((screen, landscape)) = screen else {
        let width = 1000.;
        return size(width, width / if platform == "ios" { 9. / 19.5 } else { 9. / 20. });
    };
    let (long, short) = (screen.width.max(screen.height), screen.width.min(screen.height));
    if landscape { size(long, short) } else { size(short, long) }
}

/// `resolveDeviceMiniPlayerCornerRadius`: Android frames have black corner wedges, clipped at a
/// matching radius.
pub fn device_corner_radius(platform: &str, player: Size) -> f64 {
    if platform != "android" {
        return CORNER_RADIUS;
    }
    CORNER_RADIUS.max((player.width.min(player.height) * 0.14).round())
}

/// The chat lane: its start and width, and `--chat-lane-inset-end`, the end padding that keeps
/// it there while it is centered in what is left.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Lane {
    pub left: f64,
    pub width: f64,
    pub inset_end: f64,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct CanvasLayout {
    pub chat: Lane,
    pub frame: Option<Frame>,
    pub overlaps_chat: bool,
    pub overlaps_details_card: bool,
}

/// What `resolveChatCanvasLayout` lays out around.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Canvas {
    pub container: Size,
    pub padding: f64,
    pub max_chat_width: f64,
    pub composer_height: f64,
    /// The inline details card's span and bottom edge.
    pub details_card: Option<(Span, f64)>,
    pub find_bar: Option<(Span, f64)>,
}

impl Canvas {
    pub fn new(container: Size, composer_height: f64) -> Self {
        Self {
            container,
            padding: CANVAS_PADDING,
            max_chat_width: 768.,
            composer_height,
            details_card: None,
            find_bar: None,
        }
    }
}

fn lane(container: Size, left: f64, width: f64) -> Lane {
    Lane {
        left,
        width,
        inset_end: (container.width - left * 2. - width).max(0.),
    }
}

fn with_position(frame: Frame, position: Point) -> Frame {
    Frame {
        x: position.x,
        y: position.y,
        ..frame
    }
}

/// `resolveChatCanvasLayout`: the floating player's frame, and the chat lane beside it when a
/// readable one fits there, else under it with the player kept clear of the composer.
pub fn chat_canvas_layout(canvas: &Canvas, preview: Option<(&Placement, Size)>) -> CanvasLayout {
    let container = canvas.container;
    let padding = canvas.padding;
    let max_chat = canvas.max_chat_width;
    let composer_height = canvas.composer_height;
    let centered = (container.width - padding * 2.).min(max_chat).max(0.);
    let lane_right = canvas
        .details_card
        .map_or(container.width - padding, |(card, _)| card.left - DETAILS_CARD_CLEARANCE);
    let normal_width = centered.min(lane_right - padding).max(0.);
    let normal_left = padding.max(((container.width - normal_width) / 2.).min(lane_right - normal_width));
    let mut chat = lane(container, normal_left, normal_width);
    let mut frame = None;
    let mut overlaps_chat = false;
    if let Some((placement, source)) = preview.filter(|_| container.width > 0. && container.height > 0.) {
        let resize = placement.last == Interaction::Resize;
        let mut player = resolve_frame(placement.width, placement.position, source, container, &Obstacles::default());
        let minimum_x = if resize || container.width <= padding + MIN_CHAT_WIDTH + player.width + CANVAS_GAP * 2. {
            CANVAS_GAP
        } else {
            padding + MIN_CHAT_WIDTH + CANVAS_GAP
        };
        if placement.position.is_none() {
            player.y = container.height - player.height - CANVAS_GAP;
        }
        if resize && composer_height > 0. {
            let lane_width = normal_width.min(MIN_CHAT_WIDTH);
            let transition = CANVAS_GAP.max(normal_width - lane_width);
            let lift = ((padding + normal_width + CANVAS_GAP - player.x) / transition).clamp(0., 1.);
            if lift > 0. {
                player = resolve_frame(
                    Some(player.width),
                    Some(Point { x: player.x, y: player.y }),
                    source,
                    size(container.width, (CANVAS_GAP * 2. + 1.).max(container.height - composer_height * lift)),
                    &Obstacles::default(),
                );
            }
        }
        let clamp = |frame: Frame, at: Point, obstacles: &Obstacles| {
            with_position(frame, clamp_position(at, container, frame_size(&frame), obstacles, minimum_x))
        };
        let find_bar = Obstacles {
            composer: None,
            details_card: canvas.find_bar,
        };
        let preferred = clamp(player, Point { x: player.x, y: player.y }, &find_bar);
        let drag_obstacle = match (canvas.details_card, canvas.find_bar) {
            (Some((card, card_bottom)), Some((bar, bar_bottom))) => Some((
                Span {
                    left: card.left.min(bar.left),
                    right: card.right.max(bar.right),
                },
                card_bottom.max(bar_bottom),
            )),
            (card, bar) => card.or(bar),
        };
        let card_obstacle = if resize { canvas.find_bar } else { drag_obstacle };
        player = clamp(
            player,
            Point { x: player.x, y: player.y },
            &Obstacles {
                composer: None,
                details_card: card_obstacle,
            },
        );
        let beside = |player: &Frame| {
            if player.x >= normal_left + normal_width + CANVAS_GAP {
                return Some(chat);
            }
            let width = max_chat.min(player.x - CANVAS_GAP - padding);
            if width < MIN_CHAT_WIDTH {
                return None;
            }
            Some(lane(container, normal_left.min(player.x - CANVAS_GAP - width), width))
        };
        let mut next = beside(&player);
        if next.is_none() && canvas.details_card.is_some() {
            next = beside(&preferred);
            if next.is_some() {
                player = preferred;
            }
        }
        match next {
            Some(next) => chat = next,
            None => overlaps_chat = true,
        }
        if overlaps_chat && resize {
            chat = lane(container, padding, normal_width.min(MIN_CHAT_WIDTH));
        } else if overlaps_chat {
            let composer = (
                Span {
                    left: chat.left,
                    right: chat.left + chat.width,
                },
                composer_height,
            );
            let obstacles = Obstacles {
                composer: Some(composer),
                details_card: card_obstacle,
            };
            player = resolve_frame(placement.width, placement.position, source, container, &obstacles);
            let start = placement.position.unwrap_or(Point {
                x: player.x,
                y: container.height - player.height - CANVAS_GAP,
            });
            player = clamp(player, start, &obstacles);
            if player.x < composer.0.right
                && player.x + player.width > composer.0.left
                && player.y + player.height > container.height - composer_height
            {
                player = clamp(
                    player,
                    Point { x: player.x, y: player.y },
                    &Obstacles {
                        composer: Some(composer),
                        details_card: canvas.find_bar,
                    },
                );
            }
        }
        frame = Some(player);
    }
    let overlaps_details_card = match (frame, canvas.details_card) {
        (Some(frame), Some((card, bottom))) => {
            frame.x < card.right && frame.x + frame.width > card.left && frame.y < bottom
        }
        _ => false,
    };
    CanvasLayout {
        chat,
        frame,
        overlaps_chat,
        overlaps_details_card,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONTAINER: Size = Size {
        width: 1000.,
        height: 700.,
    };
    const SOURCE: Size = Size {
        width: 1600.,
        height: 1000.,
    };

    fn composer(height: f64) -> Obstacles {
        Obstacles {
            composer: Some((
                Span {
                    left: 100.,
                    right: 900.,
                },
                height,
            )),
            details_card: None,
        }
    }

    fn frame(x: f64, y: f64, width: f64, height: f64) -> Frame {
        Frame { x, y, width, height }
    }

    #[test]
    fn shrinks_to_the_space_above_the_composer_without_losing_the_stored_width() {
        let resolved = resolve_frame(
            Some(800.),
            Some(Point { x: 100., y: 80. }),
            SOURCE,
            CONTAINER,
            &composer(300.),
        );
        assert_eq!(resolved, frame(100., EDGE_GAP, 602., 376.));
    }

    #[test]
    fn keeps_a_tall_frame_parked_beside_the_composer_across_layout_passes() {
        let phone = size(390., 844.);
        let beside = Obstacles {
            composer: Some((
                Span {
                    left: 300.,
                    right: 900.,
                },
                300.,
            )),
            details_card: None,
        };
        let resized = resize(
            frame(12., 100., 240., 519.),
            Direction::East,
            Point { x: 10., y: 0. },
            phone,
            CONTAINER,
            &beside,
        );
        assert_eq!(
            resolve_frame(
                Some(resized.width),
                Some(Point { x: resized.x, y: resized.y }),
                phone,
                CONTAINER,
                &beside
            ),
            resized
        );
    }

    #[test]
    fn fits_above_the_composer_when_a_narrower_container_pulls_a_frame_over_it() {
        let resolved = resolve_frame(
            Some(300.),
            Some(Point { x: 948., y: EDGE_GAP }),
            size(390., 844.),
            size(600., 700.),
            &Obstacles {
                composer: Some((Span { left: 0., right: 600. }, 300.)),
                details_card: None,
            },
        );
        assert!(resolved.y + resolved.height <= 700. - 300. - EDGE_GAP);
    }

    #[test]
    fn corner_resizes_project_onto_the_aspect_ratio_diagonal() {
        let start = frame(300., 200., 320., 200.);
        let resize_by = |x: f64, y: f64| {
            resize(start, Direction::SouthEast, Point { x, y }, SOURCE, CONTAINER, &Obstacles::default())
        };
        assert_eq!(resize_by(20., 100.), frame(300., 200., 379., 237.));
        let widths: Vec<f64> = [-99., -100., -101.].iter().map(|y| resize_by(160., *y).width).collect();
        assert!((widths[0] - widths[2]).abs() <= 2.);
        assert_eq!(
            resize(
                frame(600., 12., 320., 200.),
                Direction::East,
                Point { x: 500., y: 0. },
                SOURCE,
                CONTAINER,
                &Obstacles::default()
            ),
            frame(600., 12., 388., 243.)
        );
    }

    #[test]
    fn a_gesture_waits_for_the_tap_slop_and_ends_without_a_button() {
        let gesture = Gesture {
            pointer: Point { x: 100., y: 100. },
            frame: frame(600., 12., 320., 200.),
            direction: None,
            source: SOURCE,
            moved: false,
        };
        assert_eq!(step(&gesture, Point { x: 103., y: 102. }, true, CONTAINER), Step::Ignore);
        assert_eq!(step(&gesture, Point { x: 103., y: 102. }, false, CONTAINER), Step::End);
        assert_eq!(
            step(&gesture, Point { x: 50., y: 300. }, true, CONTAINER),
            Step::Move(Point { x: 550., y: 212. })
        );
        assert_eq!(
            step(&gesture, Point { x: 900., y: 900. }, true, CONTAINER),
            Step::Move(Point { x: 668., y: 488. })
        );
    }

    #[test]
    fn a_settled_resize_keeps_the_corner_opposite_the_handle() {
        let start = frame(1018., 407., 246., 154.);
        let container = size(1276., 800.);
        let settled = settle(start, Direction::NorthWest, SOURCE, size(1200., 1000.), container).unwrap();
        assert_eq!(settled.x + settled.width, start.x + start.width);
        assert_eq!(settled.y + settled.height, start.y + start.height);
        assert!(settle(start, Direction::NorthWest, SOURCE, size(800., 500.), container).is_none());
    }


    fn span(left: f64, right: f64) -> Span {
        Span { left, right }
    }

    fn player(width: Option<f64>, position: Option<Point>, last: Interaction) -> Placement {
        Placement { position, width, last }
    }

    fn canvas_layout(width: f64, preview: Option<Placement>, height: f64) -> CanvasLayout {
        let canvas = Canvas::new(size(width, height), 180.);
        chat_canvas_layout(&canvas, preview.as_ref().map(|p| (p, SOURCE)))
    }

    fn assert_clear(layout: &CanvasLayout) {
        let (frame, chat) = (layout.frame.unwrap(), layout.chat);
        assert!(frame.x + frame.width <= chat.left - 12. || frame.x >= chat.left + chat.width + 12., "{layout:?}");
    }

    #[test]
    fn an_inward_resize_never_enlarges_the_player() {
        for height in [300., 400., 600., 900.] {
            for x in [12., 200., 500., 700.] {
                let start = canvas_layout(1000., Some(player(Some(320.), Some(Point { x, y: 500. }), Interaction::Drag)), height)
                    .frame
                    .unwrap();
                let resized = resize(start, Direction::East, Point { x: -30., y: 0. }, SOURCE, size(1000., height), &Obstacles::default());
                assert!(resized.width <= start.width);
                let rendered = canvas_layout(
                    1000.,
                    Some(player(Some(resized.width), Some(Point { x: resized.x, y: resized.y }), Interaction::Resize)),
                    height,
                )
                .frame
                .unwrap();
                assert!(rendered.width <= start.width);
                assert_eq!((rendered.x, rendered.y), (start.x, start.y), "{height} {x}");
            }
        }
    }

    #[test]
    fn a_growing_player_lifts_above_the_composer_without_snapping() {
        let mut previous: Option<CanvasLayout> = None;
        for width in 480..=1100 {
            let width = f64::from(width);
            let layout = canvas_layout(
                1344.,
                Some(player(
                    Some(width),
                    Some(Point { x: 1332. - width, y: 888. - (width / 1.6).round() }),
                    Interaction::Resize,
                )),
                900.,
            );
            let frame = layout.frame.unwrap();
            if frame.x < layout.chat.left + layout.chat.width + 12. {
                assert!(frame.y + frame.height <= 708.);
            }
            assert!(layout.chat.left <= 288.);
            assert!(layout.chat.width >= 640.);
            if let Some(previous) = previous {
                let before = previous.frame.unwrap();
                assert!((frame.y - before.y).abs() <= 3.);
                assert!((frame.width - before.width).abs() <= 2.);
                assert!((layout.chat.width - previous.chat.width).abs() <= 1.);
            }
            previous = Some(layout);
        }
        let last = previous.unwrap();
        assert!(last.overlaps_chat);
        assert_eq!(last.frame.unwrap().width, 1100.);
    }

    #[test]
    fn a_player_drags_across_the_canvas_and_back() {
        for width in [900., 1000., 1004.] {
            let start = canvas_layout(width, Some(player(Some(320.), Some(Point { x: width - 332., y: 200. }), Interaction::Drag)), 900.)
                .frame
                .unwrap();
            let moved = canvas_layout(width, Some(player(Some(320.), Some(Point { x: start.x - 300., y: start.y }), Interaction::Drag)), 900.);
            assert_eq!(moved.frame, Some(Frame { x: start.x - 300., ..start }));
            let back = canvas_layout(width, Some(player(Some(320.), Some(Point { x: start.x, y: start.y }), Interaction::Drag)), 900.);
            assert_eq!(back.frame, Some(start));
        }
    }

    #[test]
    fn dragging_left_stops_before_the_player_pushes_the_chat() {
        let centered = canvas_layout(1344., None, 900.).chat;
        for x in [1100., 800., 700., 600., 400., 12., -100.] {
            let layout = canvas_layout(1344., Some(player(Some(320.), Some(Point { x, y: 500. }), Interaction::Drag)), 900.);
            assert!(layout.frame.unwrap().x >= 700.);
            assert!(layout.chat.left <= centered.left);
            assert!(layout.chat.width >= 640.);
            assert_clear(&layout);
        }
        let parked = canvas_layout(1344., Some(player(Some(320.), Some(Point { x: 12., y: 500. }), Interaction::Drag)), 900.);
        assert_eq!(parked.frame.unwrap().x, 700.);
    }

    #[test]
    fn without_a_lane_beside_it_the_player_stays_above_the_composer() {
        let layout = canvas_layout(1000., Some(player(Some(320.), Some(Point { x: 12., y: 700. }), Interaction::Drag)), 900.);
        assert_eq!(layout.chat, canvas_layout(1000., None, 900.).chat);
        let frame = layout.frame.unwrap();
        assert_eq!(frame.x, 12.);
        assert!(frame.y + frame.height <= 708.);
        let wide = Some(player(Some(480.), None, Interaction::Drag));
        assert!(canvas_layout(1200., wide, 900.).chat.width < 768.);
        assert_eq!(canvas_layout(1800., wide, 900.).chat.width, 768.);
    }

    fn card_canvas(width: f64, card: Option<(Span, f64)>, find_bar: Option<(Span, f64)>) -> Canvas {
        Canvas {
            max_chat_width: 736.,
            details_card: card,
            find_bar,
            ..Canvas::new(size(width, 988.), 180.)
        }
    }

    #[test]
    fn the_details_card_moves_and_bounds_the_chat_and_the_player() {
        let card = Some((span(1260., 1572.), 339.));
        let tall = size(240., 365.);
        let below = chat_canvas_layout(
            &card_canvas(1584., card, None),
            Some((&player(Some(240.), Some(Point { x: 1260., y: 240. }), Interaction::Drag), tall)),
        );
        assert_eq!(below.frame, Some(frame(1260., 351., 240., 365.)));
        assert!(!below.overlaps_details_card);
        assert_eq!(below.chat, Lane { left: 424., width: 736., inset_end: 0. });
        let crowded = chat_canvas_layout(&card_canvas(1344., Some((span(1052., 1332.), 339.)), None), None);
        assert_eq!((crowded.chat.left, crowded.chat.width), (1052. - 32. - 736., 736.));
        let clear = chat_canvas_layout(&card_canvas(2200., Some((span(1876., 2188.), 339.)), None), None);
        assert_eq!(clear.chat.left, (2200. - 736.) / 2.);
        let beside = chat_canvas_layout(
            &card_canvas(1584., card, None),
            Some((&player(Some(240.), Some(Point { x: 1260., y: 100. }), Interaction::Drag), size(240., 700.))),
        );
        assert_eq!(beside.frame, Some(frame(1008., 100., 240., 700.)));
        assert!(!beside.overlaps_details_card);
        assert_clear(&beside);
        let folding = chat_canvas_layout(
            &card_canvas(1584., Some((span(1260., 1572.), 600.)), None),
            Some((&player(Some(1300.), Some(Point { x: 12., y: 12. }), Interaction::Drag), size(1300., 400.))),
        );
        assert!(folding.overlaps_details_card && folding.overlaps_chat);
        assert_eq!(folding.frame, Some(frame(12., 396., 1300., 400.)));
    }

    #[test]
    fn the_player_stays_below_the_find_bar() {
        let bar = Some((span(1292., 1572.), 48.));
        for last in [Interaction::Drag, Interaction::Resize] {
            let layout = chat_canvas_layout(
                &card_canvas(1584., None, bar),
                Some((&player(Some(240.), Some(Point { x: 1332., y: 12. }), last), size(240., 365.))),
            );
            assert_eq!(layout.frame, Some(frame(1332., 60., 240., 365.)));
            assert!(!layout.overlaps_details_card);
            assert_eq!(layout.chat, Lane { left: 424., width: 736., inset_end: 0. });
        }
    }

    #[test]
    fn a_new_player_starts_at_the_canvas_bottom_right() {
        let placement = Placement::default();
        let frame = chat_canvas_layout(&Canvas::new(size(1600., 900.), 120.), Some((&placement, SOURCE)))
            .frame
            .unwrap();
        assert_eq!(frame.width, 320.);
        assert_eq!(frame.height, 200.);
        assert_eq!(frame.x, 1600. - EDGE_GAP - 320.);
        assert_eq!(frame.y, 900. - 200. - CANVAS_GAP);
        assert_eq!(browser_source(None, Some(size(640., 400.)), 2.), size(640., 400.));
        assert_eq!(device_source("ios", None), size(1000., 1000. / (9. / 19.5)));
        assert_eq!(device_source("android", Some((size(1080., 2400.), true))), size(2400., 1080.));
        assert_eq!(device_corner_radius("ios", size(240., 500.)), CORNER_RADIUS);
        assert_eq!(device_corner_radius("android", size(240., 500.)), 34.);
        assert_eq!(browser_source(Some(size(375., 667.)), None, 2.), size(750., 1334.));
    }
}
