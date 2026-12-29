//! Selection model and layout of the native overlay. Pure: no Wayland, no
//! drawing. Mirrors `selection.ts`, which drives the webview overlay, so both
//! behave the same. Units are logical (surface) pixels of one screen.

use vs_core::actions::{ActionButton, ActionKind};
use vs_core::geometry::{PhysicalPoint, PhysicalRect, Selection};

const MIN_SIDE: f64 = 6.0;
const LASSO_MIN_STEP: f64 = 4.0;
/// Height kept free for the capsule at the top of the screen.
const TOP_ZONE: f64 = 60.0;
const HANDLE_GRAB: f64 = 9.0;
const HANDLE_INSET: f64 = 6.0;

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Point {
    pub x: f64,
    pub y: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Size {
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Copy, PartialEq, Default)]
pub(super) struct Rect {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

impl Rect {
    pub const fn new(x: f64, y: f64, w: f64, h: f64) -> Self {
        Self { x, y, w, h }
    }

    fn spanning(a: Point, b: Point) -> Self {
        Self::new(
            a.x.min(b.x),
            a.y.min(b.y),
            (a.x - b.x).abs(),
            (a.y - b.y).abs(),
        )
    }

    pub fn right(&self) -> f64 {
        self.x + self.w
    }

    pub fn bottom(&self) -> f64 {
        self.y + self.h
    }

    pub fn contains(&self, p: Point) -> bool {
        p.x >= self.x && p.x <= self.right() && p.y >= self.y && p.y <= self.bottom()
    }

    fn overlaps(&self, o: &Self) -> bool {
        self.x < o.right() && self.right() > o.x && self.y < o.bottom() && self.bottom() > o.y
    }

    fn usable(&self) -> bool {
        self.w >= MIN_SIDE && self.h >= MIN_SIDE
    }

    pub fn inflated(&self, by: f64) -> Self {
        Self::new(
            self.x - by,
            self.y - by,
            self.w + 2.0 * by,
            self.h + 2.0 * by,
        )
    }

    pub fn union(&self, o: &Self) -> Self {
        let (x, y) = (self.x.min(o.x), self.y.min(o.y));
        Self::new(
            x,
            y,
            self.right().max(o.right()) - x,
            self.bottom().max(o.bottom()) - y,
        )
    }
}

/// Like `f64::clamp`, but an inverted range yields `min` instead of a panic.
fn clamp(v: f64, min: f64, max: f64) -> f64 {
    v.min(max).max(min)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) enum Mode {
    #[default]
    Rect,
    Lasso,
}

/// A resize handle: which edge it moves on each axis (-1, 0 or 1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) struct Handle {
    pub dx: i8,
    pub dy: i8,
}

pub(super) const HANDLES: [Handle; 8] = [
    Handle { dx: -1, dy: -1 },
    Handle { dx: 0, dy: -1 },
    Handle { dx: 1, dy: -1 },
    Handle { dx: 1, dy: 0 },
    Handle { dx: 1, dy: 1 },
    Handle { dx: 0, dy: 1 },
    Handle { dx: -1, dy: 1 },
    Handle { dx: -1, dy: 0 },
];

impl Handle {
    /// Centre of the handle, kept inside the screen.
    pub fn position(self, r: &Rect, view: Size) -> Point {
        let along = |d: i8, start: f64, len: f64| start + len * (f64::from(d) + 1.0) / 2.0;
        Point {
            x: clamp(
                along(self.dx, r.x, r.w),
                HANDLE_INSET,
                view.w - HANDLE_INSET,
            ),
            y: clamp(
                along(self.dy, r.y, r.h),
                HANDLE_INSET,
                view.h - HANDLE_INSET,
            ),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
enum Drag {
    Draw {
        start: Point,
    },
    Move {
        start: Point,
        origin: Rect,
        outline: Vec<Point>,
    },
    Resize {
        handle: Handle,
        start: Point,
        origin: Rect,
    },
}

/// What is under the pointer inside the selection area.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Zone {
    Handle(Handle),
    Inside,
    Outside,
}

#[derive(Debug, Default)]
pub(super) struct Model {
    view: Size,
    /// Frame pixels per logical pixel.
    scale: Size,
    pub mode: Mode,
    drag: Option<Drag>,
    rect: Option<Rect>,
    /// Lasso points. Non-empty exactly when the selection is a lasso.
    outline: Vec<Point>,
}

impl Model {
    /// Starts on another screen. Any selection belongs to the old one.
    pub fn enter_screen(&mut self, view: Size, frame: Size) {
        self.clear();
        self.view = view;
        self.scale = Size {
            w: frame.w / view.w.max(1.0),
            h: frame.h / view.h.max(1.0),
        };
    }

    pub fn clear(&mut self) {
        self.drag = None;
        self.rect = None;
        self.outline.clear();
    }

    pub fn dragging(&self) -> bool {
        self.drag.is_some()
    }

    pub fn rect(&self) -> Option<Rect> {
        self.rect
    }

    pub fn outline(&self) -> &[Point] {
        &self.outline
    }

    pub fn is_empty(&self) -> bool {
        self.rect.is_none() && self.drag.is_none()
    }

    /// Whether the outline is still being drawn, so it is shown open.
    pub fn drawing(&self) -> bool {
        matches!(self.drag, Some(Drag::Draw { .. }))
    }

    /// The finished selection, on which actions can run.
    pub fn committed(&self) -> Option<Rect> {
        self.rect.filter(|_| self.drag.is_none())
    }

    pub fn has_handles(&self) -> bool {
        self.committed().is_some() && self.outline.is_empty()
    }

    fn clamp_point(&self, p: Point) -> Point {
        Point {
            x: clamp(p.x, 0.0, self.view.w),
            y: clamp(p.y, 0.0, self.view.h),
        }
    }

    pub fn zone(&self, p: Point) -> Zone {
        let Some(rect) = self.committed() else {
            return Zone::Outside;
        };
        if self.has_handles() {
            // Corners win over edges when a small selection makes them overlap.
            let near = |h: &&Handle| {
                let c = h.position(&rect, self.view);
                (c.x - p.x).hypot(c.y - p.y) <= HANDLE_GRAB
            };
            let corners = HANDLES.iter().filter(|h| h.dx != 0 && h.dy != 0);
            let edges = HANDLES.iter().filter(|h| h.dx == 0 || h.dy == 0);
            if let Some(h) = corners.chain(edges).find(near) {
                return Zone::Handle(*h);
            }
        }
        if rect.contains(p) {
            Zone::Inside
        } else {
            Zone::Outside
        }
    }

    pub fn press(&mut self, p: Point, shift: bool) {
        let start = self.clamp_point(p);
        self.drag = Some(match (self.zone(start), self.committed()) {
            (Zone::Handle(handle), Some(origin)) => Drag::Resize {
                handle,
                start,
                origin,
            },
            (Zone::Inside, Some(origin)) => Drag::Move {
                start,
                origin,
                outline: self.outline.clone(),
            },
            _ => {
                self.outline.clear();
                if self.mode == Mode::Lasso || shift {
                    self.outline.push(start);
                }
                self.rect = Some(Rect::spanning(start, start));
                Drag::Draw { start }
            }
        });
    }

    pub fn motion(&mut self, p: Point) {
        let p = self.clamp_point(p);
        match &self.drag {
            None => {}
            Some(Drag::Draw { start }) => {
                if let (Some(last), Some(rect)) = (self.outline.last(), self.rect) {
                    if (last.x - p.x).hypot(last.y - p.y) >= LASSO_MIN_STEP {
                        self.outline.push(p);
                        self.rect = Some(rect.union(&Rect::spanning(p, p)));
                    }
                } else {
                    self.rect = Some(Rect::spanning(*start, p));
                }
            }
            Some(Drag::Move {
                start,
                origin,
                outline,
            }) => {
                let moved = self.moved(origin, p.x - start.x, p.y - start.y);
                self.outline = shifted(outline, moved.x - origin.x, moved.y - origin.y);
                self.rect = Some(moved);
            }
            Some(Drag::Resize {
                handle,
                start,
                origin,
            }) => {
                self.rect = Some(self.resized(origin, *handle, p.x - start.x, p.y - start.y));
            }
        }
    }

    pub fn release(&mut self, p: Point) {
        self.motion(p);
        if let Some(Drag::Draw { .. }) = self.drag.take() {
            if self.outline.len() < 3 {
                self.outline.clear();
            }
            if !self.rect.is_some_and(|r| r.usable()) {
                self.clear();
            }
        }
    }

    pub fn set_mode(&mut self, mode: Mode) {
        self.mode = mode;
        // Switching to the frame turns a finished lasso into its bounding box.
        if mode == Mode::Rect && self.drag.is_none() {
            self.outline.clear();
        }
    }

    pub fn select_all(&mut self) {
        self.clear();
        self.rect = Some(Rect::new(0.0, 0.0, self.view.w, self.view.h));
    }

    /// Moves the finished selection by frame pixels.
    pub fn nudge(&mut self, dx: f64, dy: f64) {
        if let Some(from) = self.committed() {
            let to = self.moved(&from, dx / self.scale.w, dy / self.scale.h);
            self.outline = shifted(&self.outline, to.x - from.x, to.y - from.y);
            self.rect = Some(to);
        }
    }

    fn moved(&self, r: &Rect, dx: f64, dy: f64) -> Rect {
        Rect {
            x: clamp(snap(r.x + dx, self.scale.w), 0.0, self.view.w - r.w),
            y: clamp(snap(r.y + dy, self.scale.h), 0.0, self.view.h - r.h),
            ..*r
        }
    }

    fn resized(&self, r: &Rect, handle: Handle, dx: f64, dy: f64) -> Rect {
        let axis = |edge: i8, start: f64, end: f64, by: f64, scale: f64, max: f64| match edge {
            -1 => (clamp(snap(start + by, scale), 0.0, end - MIN_SIDE), end),
            1 => (start, clamp(snap(end + by, scale), start + MIN_SIDE, max)),
            _ => (start, end),
        };
        let (left, right) = axis(handle.dx, r.x, r.right(), dx, self.scale.w, self.view.w);
        let (top, bottom) = axis(handle.dy, r.y, r.bottom(), dy, self.scale.h, self.view.h);
        Rect::new(left, top, right - left, bottom - top)
    }

    fn to_frame(&self, p: Point) -> PhysicalPoint {
        let px = |v: f64, scale: f64, max: f64| (clamp(v, 0.0, max) * scale).round() as i32;
        PhysicalPoint {
            x: px(p.x, self.scale.w, self.view.w),
            y: px(p.y, self.scale.h, self.view.h),
        }
    }

    /// Selected rectangle in frame pixels.
    pub fn frame_rect(&self) -> Option<PhysicalRect> {
        let r = self.rect?;
        let a = self.to_frame(Point { x: r.x, y: r.y });
        let b = self.to_frame(Point {
            x: r.right(),
            y: r.bottom(),
        });
        Some(PhysicalRect::new(
            a.x,
            a.y,
            a.x.abs_diff(b.x),
            a.y.abs_diff(b.y),
        ))
    }

    pub fn selection(&self) -> Option<Selection> {
        self.committed()?;
        if self.outline.len() >= 3 {
            let points = self.outline.iter().map(|p| self.to_frame(*p)).collect();
            return Some(Selection::Lasso { points });
        }
        Some(Selection::Rect {
            rect: self.frame_rect()?,
        })
    }
}

/// Nearest coordinate on a frame pixel edge.
fn snap(v: f64, scale: f64) -> f64 {
    (v * scale).round() / scale
}

fn shifted(points: &[Point], dx: f64, dy: f64) -> Vec<Point> {
    points
        .iter()
        .map(|p| Point {
            x: p.x + dx,
            y: p.y + dy,
        })
        .collect()
}

// ----------------------------------------------------------------- layout --

/// The dimmed area around `hole` as four non-overlapping rectangles.
pub(super) fn dim_panels(hole: Option<Rect>, view: Size) -> [Rect; 4] {
    let r = hole.unwrap_or_default();
    [
        Rect::new(0.0, 0.0, view.w, r.y),
        Rect::new(0.0, r.bottom(), view.w, view.h - r.bottom()),
        Rect::new(0.0, r.y, r.x, r.h),
        Rect::new(r.right(), r.y, view.w - r.right(), r.h),
    ]
}

fn capsule_zone(view: Size) -> Rect {
    Rect::new(view.w / 2.0 - 140.0, 0.0, 280.0, TOP_ZONE)
}

fn fits(r: &Rect, view: Size, margin: f64) -> bool {
    r.x >= margin
        && r.right() + margin <= view.w
        && r.y >= margin
        && r.bottom() + margin <= view.h
        && !r.overlaps(&capsule_zone(view))
}

/// Action bar: below the selection, else above, right, left, else the bottom edge.
pub(super) fn bar_position(sel: &Rect, bar: Size, view: Size) -> Point {
    const MARGIN: f64 = 12.0;
    let left = clamp(
        (sel.x + (sel.w - bar.w) / 2.0).round(),
        MARGIN,
        view.w - bar.w - MARGIN,
    );
    let mid = clamp(
        (sel.y + (sel.h - bar.h) / 2.0).round(),
        MARGIN,
        view.h - bar.h - MARGIN,
    );
    [
        (left, sel.bottom() + MARGIN),
        (left, sel.y - bar.h - MARGIN),
        (sel.right() + MARGIN, mid),
        (sel.x - bar.w - MARGIN, mid),
    ]
    .into_iter()
    .map(|(x, y)| Rect::new(x.round(), y.round(), bar.w, bar.h))
    .find(|r| fits(r, view, MARGIN))
    .map_or(
        Point {
            x: left,
            y: (view.h - bar.h - MARGIN).max(TOP_ZONE + 4.0).round(),
        },
        |r| Point { x: r.x, y: r.y },
    )
}

/// Size pill: above the selection, else below, above the bar, else inside.
pub(super) fn pill_position(sel: &Rect, pill: Size, view: Size, bar: Option<Rect>) -> Point {
    const MARGIN: f64 = 8.0;
    let x_max = view.w - pill.w - MARGIN;
    let outside = clamp(sel.x, MARGIN, x_max);
    let inside = clamp(sel.x + MARGIN, MARGIN, x_max);
    let inside_top = clamp(sel.y + MARGIN, MARGIN, view.h - pill.h - MARGIN);
    let above_bar = bar.map(|b| (outside, b.y - pill.h - MARGIN));
    let place = |(x, y): (f64, f64)| Rect::new(x.round(), y.round(), pill.w, pill.h);
    let free =
        |r: &Rect| fits(r, view, MARGIN) && bar.is_none_or(|b| !r.overlaps(&b.inflated(4.0)));
    [
        Some((outside, sel.y - pill.h - MARGIN)),
        Some((outside, sel.bottom() + MARGIN)),
        above_bar.filter(|&at| !place(at).overlaps(sel)),
        Some((inside, inside_top)),
        Some((inside, sel.bottom() - pill.h - MARGIN)),
    ]
    .into_iter()
    .flatten()
    .map(place)
    .find(free)
    .map_or(
        Point {
            x: outside.round(),
            y: inside_top.round(),
        },
        |r| Point { x: r.x, y: r.y },
    )
}

// --------------------------------------------------------------- keyboard --

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(super) struct Modifiers {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
    pub logo: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Command {
    Cancel,
    ToggleMode,
    SelectAll,
    Nudge(f64, f64),
    Run(ActionKind),
}

/// Default action of Enter: the first engine.
pub(super) fn primary(actions: &[ActionButton]) -> Option<&ActionButton> {
    actions
        .iter()
        .find(|b| matches!(b.action, ActionKind::Search { .. }))
        .or(actions.first())
}

/// Letters and digits by evdev code, so shortcuts ignore the keyboard layout.
fn shortcut_key(code: u32) -> Option<&'static str> {
    const DIGITS: [&str; 9] = ["1", "2", "3", "4", "5", "6", "7", "8", "9"];
    match code {
        2..=10 => Some(DIGITS[code as usize - 2]),
        79..=81 => Some(DIGITS[code as usize - 79]),
        75..=77 => Some(DIGITS[code as usize - 72]),
        71..=73 => Some(DIGITS[code as usize - 65]),
        46 => Some("C"),
        20 => Some("T"),
        19 => Some("R"),
        _ => None,
    }
}

/// `code` is a Linux evdev key code (`input-event-codes.h`).
pub(super) fn command(
    code: u32,
    mods: Modifiers,
    actions: &[ActionButton],
    has_selection: bool,
) -> Option<Command> {
    const ESC: u32 = 1;
    const KEY_A: u32 = 30;
    const KEY_C: u32 = 46;
    const KEY_L: u32 = 38;
    if code == ESC {
        return Some(Command::Cancel);
    }
    if mods.alt || mods.logo {
        return None;
    }
    if mods.ctrl {
        return match code {
            KEY_A => Some(Command::SelectAll),
            KEY_C if has_selection => Some(Command::Run(ActionKind::CopyImage)),
            _ => None,
        };
    }
    if code == KEY_L && !mods.shift {
        return Some(Command::ToggleMode);
    }
    if !has_selection {
        return None;
    }
    let step = if mods.shift { 10.0 } else { 1.0 };
    match code {
        105 => return Some(Command::Nudge(-step, 0.0)),
        106 => return Some(Command::Nudge(step, 0.0)),
        103 => return Some(Command::Nudge(0.0, -step)),
        108 => return Some(Command::Nudge(0.0, step)),
        28 | 96 => return primary(actions).map(|b| Command::Run(b.action.clone())),
        _ if mods.shift => return None,
        _ => {}
    }
    let key = shortcut_key(code)?;
    actions
        .iter()
        .find(|b| b.shortcut.as_deref() == Some(key))
        .map(|b| Command::Run(b.action.clone()))
}

#[cfg(test)]
mod tests {
    use vs_core::engines::EngineId;

    use super::*;

    const VIEW: Size = Size {
        w: 1920.0,
        h: 1080.0,
    };

    fn at(x: f64, y: f64) -> Point {
        Point { x, y }
    }

    fn model(scale: f64) -> Model {
        let mut m = Model::default();
        let frame = Size {
            w: VIEW.w * scale,
            h: VIEW.h * scale,
        };
        m.enter_screen(VIEW, frame);
        m
    }

    fn drawn(scale: f64, a: Point, b: Point) -> Model {
        let mut m = model(scale);
        m.press(a, false);
        m.release(b);
        m
    }

    #[test]
    fn draws_a_rectangle_in_any_direction_and_reports_frame_pixels() {
        let m = drawn(1.5, at(300.0, 200.0), at(100.0, 100.0));
        assert_eq!(m.committed(), Some(Rect::new(100.0, 100.0, 200.0, 100.0)));
        assert_eq!(
            m.selection(),
            Some(Selection::Rect {
                rect: PhysicalRect::new(150, 150, 300, 150)
            })
        );
    }

    #[test]
    fn a_click_selects_nothing() {
        let m = drawn(1.0, at(10.0, 10.0), at(12.0, 12.0));
        assert!(m.is_empty());
        assert_eq!(m.selection(), None);
    }

    #[test]
    fn moves_inside_the_screen_and_keeps_its_size() {
        let mut m = drawn(1.0, at(100.0, 100.0), at(300.0, 200.0));
        assert_eq!(m.zone(at(200.0, 150.0)), Zone::Inside);
        m.press(at(200.0, 150.0), false);
        assert!(m.committed().is_none(), "no actions during a drag");
        m.motion(at(-500.0, 160.0));
        assert_eq!(m.rect(), Some(Rect::new(0.0, 110.0, 200.0, 100.0)));
        m.release(at(5000.0, 5000.0));
        assert_eq!(m.committed(), Some(Rect::new(1720.0, 980.0, 200.0, 100.0)));
    }

    #[test]
    fn resizes_from_a_corner_and_an_edge() {
        let mut m = drawn(1.0, at(100.0, 100.0), at(300.0, 200.0));
        assert_eq!(
            m.zone(at(303.0, 203.0)),
            Zone::Handle(Handle { dx: 1, dy: 1 })
        );
        m.press(at(300.0, 200.0), false);
        m.release(at(400.0, 260.0));
        assert_eq!(m.rect(), Some(Rect::new(100.0, 100.0, 300.0, 160.0)));
        // The left edge stops before it crosses the right one.
        m.press(at(100.0, 180.0), false);
        m.release(at(900.0, 0.0));
        assert_eq!(m.rect(), Some(Rect::new(394.0, 100.0, 6.0, 160.0)));
    }

    #[test]
    fn lasso_keeps_its_outline_when_moved() {
        let mut m = model(1.0);
        m.press(at(100.0, 100.0), true);
        for p in [at(200.0, 100.0), at(201.0, 100.0), at(200.0, 200.0)] {
            m.motion(p);
        }
        m.release(at(200.0, 200.0));
        assert_eq!(m.outline().len(), 3, "steps under 4 px are dropped");
        assert!(!m.has_handles());
        m.press(at(150.0, 150.0), false);
        m.release(at(160.0, 150.0));
        assert_eq!(m.outline()[0], at(110.0, 100.0));
        assert!(matches!(m.selection(), Some(Selection::Lasso { points }) if points.len() == 3));
        m.set_mode(Mode::Rect);
        assert!(matches!(m.selection(), Some(Selection::Rect { .. })));
    }

    #[test]
    fn nudge_moves_by_frame_pixels() {
        let mut m = drawn(2.0, at(100.0, 100.0), at(200.0, 200.0));
        m.nudge(1.0, 0.0);
        assert_eq!(m.frame_rect(), Some(PhysicalRect::new(201, 200, 200, 200)));
    }

    #[test]
    fn panels_cover_everything_but_the_hole() {
        let area = |rs: &[Rect]| rs.iter().map(|r| r.w * r.h).sum::<f64>();
        let whole = VIEW.w * VIEW.h;
        assert_eq!(area(&dim_panels(None, VIEW)), whole);
        let hole = Rect::new(10.0, 20.0, 300.0, 400.0);
        assert_eq!(area(&dim_panels(Some(hole), VIEW)), whole - 120_000.0);
    }

    #[test]
    fn bar_and_pill_never_leave_the_screen_or_overlap() {
        let (bar, pill) = (Size { w: 700.0, h: 44.0 }, Size { w: 92.0, h: 24.0 });
        for (x, y, w, h) in [
            (800.0, 400.0, 300.0, 200.0),
            (0.0, 0.0, 1920.0, 1080.0),
            (900.0, 0.0, 100.0, 1080.0),
            (0.0, 1000.0, 50.0, 80.0),
            (1800.0, 5.0, 120.0, 40.0),
        ] {
            let sel = Rect::new(x, y, w, h);
            let b = bar_position(&sel, bar, VIEW);
            let b = Rect::new(b.x, b.y, bar.w, bar.h);
            let p = pill_position(&sel, pill, VIEW, Some(b));
            let p = Rect::new(p.x, p.y, pill.w, pill.h);
            for r in [b, p] {
                assert!(fits(&r, VIEW, 0.0), "{r:?} for {sel:?}");
            }
            assert!(!b.overlaps(&p), "{b:?} {p:?} for {sel:?}");
        }
        // A screen narrower than the bar must not panic.
        bar_position(&Rect::default(), bar, Size { w: 300.0, h: 200.0 });
    }

    #[test]
    fn keys_follow_the_physical_layout_and_modifiers() {
        let search = ActionKind::Search {
            engine_id: EngineId("bing".into()),
        };
        let button = |action: &ActionKind, key: &str| ActionButton {
            label: key.into(),
            action: action.clone(),
            shortcut: Some(key.into()),
        };
        let actions = [
            button(&search, "1"),
            button(&ActionKind::CopyImage, "C"),
            button(&ActionKind::Ocr, "T"),
        ];
        let none = Modifiers::default();
        let ctrl = Modifiers { ctrl: true, ..none };
        let shift = Modifiers {
            shift: true,
            ..none
        };
        let run = |code, mods, sel| command(code, mods, &actions, sel);
        assert_eq!(run(1, ctrl, false), Some(Command::Cancel));
        assert_eq!(run(38, none, false), Some(Command::ToggleMode));
        assert_eq!(run(30, ctrl, false), Some(Command::SelectAll));
        for digit_one in [2, 79] {
            assert_eq!(
                run(digit_one, none, true),
                Some(Command::Run(search.clone()))
            );
        }
        assert_eq!(run(28, none, true), Some(Command::Run(search.clone())));
        assert_eq!(
            run(46, ctrl, true),
            Some(Command::Run(ActionKind::CopyImage))
        );
        assert_eq!(run(20, none, true), Some(Command::Run(ActionKind::Ocr)));
        assert_eq!(run(106, shift, true), Some(Command::Nudge(10.0, 0.0)));
        // Nothing to act on, unknown digit, or a foreign modifier.
        assert_eq!(run(2, none, false), None);
        assert_eq!(run(3, none, true), None);
        assert_eq!(run(2, Modifiers { alt: true, ..none }, true), None);
    }
}
