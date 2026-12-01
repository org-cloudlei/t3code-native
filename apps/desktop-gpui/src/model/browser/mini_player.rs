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

/// The frame `resolveChatCanvasLayout` gives the player, with no details card or find bar.
pub fn canvas_frame(container: Size, placement: &Placement, source: Size, composer_height: f64) -> Option<Frame> {
    if container.width <= 0. || container.height <= 0. {
        return None;
    }
    let padding = CANVAS_PADDING;
    let normal_width = (container.width - padding * 2.).clamp(0., 768.);
    let normal_left = padding.max((container.width - normal_width) / 2.);
    let mut frame = resolve_frame(
        placement.width,
        placement.position,
        source,
        container,
        &Obstacles::default(),
    );
    let minimum_x = if placement.last == Interaction::Resize
        || container.width <= padding + MIN_CHAT_WIDTH + frame.width + CANVAS_GAP * 2.
    {
        CANVAS_GAP
    } else {
        padding + MIN_CHAT_WIDTH + CANVAS_GAP
    };
    if placement.position.is_none() {
        frame.y = container.height - frame.height - CANVAS_GAP;
    }
    if placement.last == Interaction::Resize && composer_height > 0. {
        let lane = normal_width.min(MIN_CHAT_WIDTH);
        let transition = CANVAS_GAP.max(normal_width - lane);
        let lift = ((padding + normal_width + CANVAS_GAP - frame.x) / transition).clamp(0., 1.);
        if lift > 0. {
            frame = resolve_frame(
                Some(frame.width),
                Some(Point { x: frame.x, y: frame.y }),
                source,
                size(
                    container.width,
                    (CANVAS_GAP * 2. + 1.).max(container.height - composer_height * lift),
                ),
                &Obstacles::default(),
            );
        }
    }
    let position = clamp_position(
        Point { x: frame.x, y: frame.y },
        container,
        frame_size(&frame),
        &Obstacles::default(),
        minimum_x,
    );
    frame.x = position.x;
    frame.y = position.y;
    let beside = frame.x >= normal_left + normal_width + CANVAS_GAP
        || (frame.x - CANVAS_GAP - padding).min(768.) >= MIN_CHAT_WIDTH;
    if !beside && placement.last != Interaction::Resize {
        let chat = (normal_left, normal_left + normal_width);
        let obstacles = Obstacles {
            composer: Some((
                Span {
                    left: chat.0,
                    right: chat.1,
                },
                composer_height,
            )),
            details_card: None,
        };
        let resolved = resolve_frame(placement.width, placement.position, source, container, &obstacles);
        let start = placement.position.unwrap_or(Point {
            x: resolved.x,
            y: container.height - resolved.height - CANVAS_GAP,
        });
        let position = clamp_position(start, container, frame_size(&resolved), &obstacles, minimum_x);
        frame = frame_at(position, frame_size(&resolved));
    }
    Some(frame)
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

    #[test]
    fn a_new_player_starts_at_the_canvas_bottom_right() {
        let placement = Placement::default();
        let frame = canvas_frame(size(1600., 900.), &placement, SOURCE, 120.).unwrap();
        assert_eq!(frame.width, 320.);
        assert_eq!(frame.height, 200.);
        assert_eq!(frame.x, 1600. - EDGE_GAP - 320.);
        assert_eq!(frame.y, 900. - 200. - CANVAS_GAP);
        assert_eq!(browser_source(None, Some(size(640., 400.)), 2.), size(640., 400.));
        assert_eq!(browser_source(Some(size(375., 667.)), None, 2.), size(750., 1334.));
    }
}
