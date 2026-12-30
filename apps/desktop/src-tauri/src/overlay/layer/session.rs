//! One capture on its own Wayland connection: freeze, show, select, close.

use std::io::ErrorKind;
use std::os::fd::AsFd;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::i18n::tr;
use gtk::cairo;
use rustix::event::{PollFd, PollFlags, Timespec, poll};
use vs_core::actions::ActionButton;
use vs_core::geometry::{DisplayLayout, MonitorId, MonitorInfo, PhysicalRect};
use vs_platform::capture::{kde, kwin::KwinScreenshot};
use wayland_client::backend::WaylandError;
use wayland_client::globals::{GlobalListContents, registry_queue_init};
use wayland_client::protocol::{
    wl_buffer::{self, WlBuffer},
    wl_callback::{self, WlCallback},
    wl_compositor::WlCompositor,
    wl_keyboard::{self, WlKeyboard},
    wl_output::{self, WlOutput},
    wl_pointer::{self, WlPointer},
    wl_region::WlRegion,
    wl_registry::{self, WlRegistry},
    wl_seat::{self, WlSeat},
    wl_shm::{self, Format, WlShm},
    wl_shm_pool::WlShmPool,
    wl_subcompositor::WlSubcompositor,
    wl_subsurface::WlSubsurface,
    wl_surface::WlSurface,
    wl_touch::{self, WlTouch},
};
use wayland_client::{Connection, Dispatch, Proxy, QueueHandle, WEnum, delegate_noop};
use wayland_protocols::wp::cursor_shape::v1::client::{
    wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
    wp_cursor_shape_manager_v1::WpCursorShapeManagerV1,
};
use wayland_protocols::wp::single_pixel_buffer::v1::client::wp_single_pixel_buffer_manager_v1::WpSinglePixelBufferManagerV1;
use wayland_protocols::wp::viewporter::client::{
    wp_viewport::WpViewport, wp_viewporter::WpViewporter,
};
use wayland_protocols::xdg::xdg_output::zv1::client::{
    zxdg_output_manager_v1::ZxdgOutputManagerV1,
    zxdg_output_v1::{self, ZxdgOutputV1},
};
use wayland_protocols_wlr::layer_shell::v1::client::{
    zwlr_layer_shell_v1::{Layer, ZwlrLayerShellV1},
    zwlr_layer_surface_v1::{self, Anchor, KeyboardInteractivity, ZwlrLayerSurfaceV1},
};

use super::paint::{self, Fonts, Press, Rgba, SHADOW, Sprite, Theme, Toolbar};
use super::scene::{
    Command, HANDLES, Mode, Model, Modifiers, Point, Rect, Size, Zone, bar_position, command,
    dim_panels, pill_position, primary,
};
use super::shm::{Frame, Memory};
use super::{Job, Outcome};

/// The layer-shell namespace. KWin maps it to a window type and fades or scales
/// every type except docks and desktops in over 150-350 ms. A dock is on screen,
/// complete, in its first frame, and gone as quickly.
const NAMESPACE: &str = "dock";
const DIM: f64 = 0.44;
const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;

type Queue = QueueHandle<Session>;

/// Whether this compositor offers everything the native overlay needs.
pub(in crate::overlay) fn supported() -> bool {
    struct Probe;
    impl Dispatch<WlRegistry, GlobalListContents> for Probe {
        fn event(
            _: &mut Self,
            _: &WlRegistry,
            _: wl_registry::Event,
            _: &GlobalListContents,
            _: &Connection,
            _: &QueueHandle<Self>,
        ) {
        }
    }
    let Ok(conn) = Connection::connect_to_env() else {
        return false;
    };
    let Ok((globals, _queue)) = registry_queue_init::<Probe>(&conn) else {
        return false;
    };
    let names = globals.contents().clone_list();
    [
        ZwlrLayerShellV1::interface().name,
        WlSubcompositor::interface().name,
        WpViewporter::interface().name,
        WpSinglePixelBufferManagerV1::interface().name,
        WpCursorShapeManagerV1::interface().name,
        ZxdgOutputManagerV1::interface().name,
    ]
    .iter()
    .all(|needed| names.iter().any(|g| g.interface == *needed))
}

struct Globals {
    compositor: WlCompositor,
    subcompositor: WlSubcompositor,
    shm: WlShm,
    viewporter: WpViewporter,
    pixels: WpSinglePixelBufferManagerV1,
}

/// What to do when the compositor has finished reading a buffer.
enum Release {
    Destroy,
    MarkFree(Arc<AtomicBool>),
}

impl Globals {
    fn buffer(
        &self,
        memory: &Memory,
        size: (i32, i32, i32),
        format: Format,
        release: Release,
        qh: &Queue,
    ) -> WlBuffer {
        let (width, height, stride) = size;
        let len = memory.map.len() as i32;
        let pool = self.shm.create_pool(memory.file.as_fd(), len, qh, ());
        let buffer = pool.create_buffer(0, width, height, stride, format, qh, release);
        pool.destroy();
        buffer
    }

    fn pixel(&self, color: Rgba, qh: &Queue) -> WlBuffer {
        // Premultiplied, as the protocol requires.
        let c = |v: f64| (v * color.3 * f64::from(u32::MAX)) as u32;
        self.pixels.create_u32_rgba_buffer(
            c(color.0),
            c(color.1),
            c(color.2),
            c(1.0),
            qh,
            Release::MarkFree(Arc::default()),
        )
    }
}

/// Integer rectangle on the surface: x, y, width, height.
type Place = (i32, i32, i32, i32);

/// A synchronized subsurface. Changes apply together with the parent's commit.
struct Part {
    surface: WlSurface,
    position: WlSubsurface,
    viewport: WpViewport,
    placed: Option<Place>,
}

impl Part {
    fn new(globals: &Globals, parent: &WlSurface, through: &WlRegion, qh: &Queue) -> Self {
        let surface = globals.compositor.create_surface(qh, ());
        surface.set_input_region(Some(through));
        Self {
            position: globals
                .subcompositor
                .get_subsurface(&surface, parent, qh, ()),
            viewport: globals.viewporter.get_viewport(&surface, qh, ()),
            surface,
            placed: None,
        }
    }

    fn attach(&self, buffer: &WlBuffer) {
        self.surface.attach(Some(buffer), 0, 0);
        self.surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
    }

    /// Shows `buffer` stretched over `place`; an empty place hides the part.
    /// With `repaint`, the buffer has new contents.
    fn place(&mut self, place: Place, buffer: Option<&WlBuffer>, repaint: bool) {
        let place = Some(place).filter(|p| p.2 > 0 && p.3 > 0);
        if place == self.placed && !(repaint && place.is_some()) {
            return;
        }
        let Some((x, y, w, h)) = place else {
            self.surface.attach(None, 0, 0);
            self.surface.commit();
            self.placed = None;
            return;
        };
        let old = self.placed.replace((x, y, w, h));
        if old.map(|p| (p.0, p.1)) != Some((x, y)) {
            self.position.set_position(x, y);
        }
        let resized = old.map(|p| (p.2, p.3)) != Some((w, h));
        if resized {
            self.viewport.set_destination(w, h);
        }
        if (repaint || old.is_none())
            && let Some(buffer) = buffer
        {
            self.attach(buffer);
        }
        if resized || repaint {
            self.surface.commit();
        }
    }

    fn hide(&mut self) {
        self.place((0, 0, 0, 0), None, false);
    }
}

/// A part with its own drawing, repainted only when `key` changes.
struct Panel<K> {
    part: Part,
    key: Option<K>,
    size: Size,
}

impl<K: PartialEq> Panel<K> {
    fn new(part: Part) -> Self {
        Self {
            part,
            key: None,
            size: Size::default(),
        }
    }

    fn hide(&mut self) {
        self.part.hide();
        self.key = None;
    }

    fn moved(&mut self, at: Point) {
        if self.key.is_some() {
            self.part.place(sprite_place(self.size, at), None, false);
        }
    }

    fn painted(&mut self, key: K, sprite: &Sprite, at: Point, globals: &Globals, qh: &Queue) {
        if let Some(buffer) = upload(sprite, globals, Release::Destroy, qh) {
            self.key = Some(key);
            self.size = sprite.size;
            self.part
                .place(sprite_place(sprite.size, at), Some(&buffer), true);
        }
    }
}

fn sprite_place(size: Size, at: Point) -> Place {
    let px = |v: f64| v.round() as i32;
    (
        px(at.x - SHADOW),
        px(at.y - SHADOW),
        px(size.w + 2.0 * SHADOW),
        px(size.h + 2.0 * SHADOW),
    )
}

fn upload(sprite: &Sprite, globals: &Globals, release: Release, qh: &Queue) -> Option<WlBuffer> {
    let image = &sprite.image;
    let (w, h, stride) = (image.width(), image.height(), image.stride());
    let mut memory = Memory::new(stride as usize * h as usize).ok()?;
    image.flush();
    image
        .with_data(|data| memory.map.copy_from_slice(data))
        .ok()?;
    Some(globals.buffer(&memory, (w, h, stride), Format::Argb8888, release, qh))
}

/// One of the two full-screen buffers of the lasso layer.
struct Canvas {
    memory: Memory,
    buffer: WlBuffer,
    busy: Arc<AtomicBool>,
    /// Area that differs from the current outline.
    stale: Rect,
}

/// The lasso layer: the only thing repainted at screen size, so it repaints
/// just the area that changed.
struct Lasso {
    part: Part,
    canvases: Vec<Canvas>,
    drawn: Option<Rect>,
}

impl Lasso {
    fn hide(&mut self) {
        // The buffers stay for the next outline, which repaints them in full.
        self.part.hide();
        self.drawn = None;
    }

    /// Returns `false` when the compositor still holds both buffers.
    fn paint(&mut self, model: &Model, view: Size, frame: &Frame, look: &Look, qh: &Queue) -> bool {
        let whole = Rect::new(0.0, 0.0, view.w, view.h);
        let Some(bounds) = model.rect().map(|r| r.inflated(4.0)) else {
            return true;
        };
        let changed = self.drawn.map_or(whole, |old| old.union(&bounds));
        let (w, h) = (frame.width as i32, frame.height as i32);
        if self.canvases.is_empty() {
            for _ in 0..2 {
                let Ok(memory) = Memory::new(w as usize * h as usize * 4) else {
                    return true;
                };
                let busy = Arc::<AtomicBool>::default();
                let release = Release::MarkFree(busy.clone());
                let buffer =
                    look.globals
                        .buffer(&memory, (w, h, w * 4), Format::Argb8888, release, qh);
                self.canvases.push(Canvas {
                    memory,
                    buffer,
                    busy,
                    stale: whole,
                });
            }
        }
        let Some(index) = self
            .canvases
            .iter()
            .position(|c| !c.busy.load(Ordering::Relaxed))
        else {
            return false;
        };
        for c in &mut self.canvases {
            c.stale = if c.stale.w > 0.0 {
                c.stale.union(&changed)
            } else {
                changed
            };
        }
        let canvas = &mut self.canvases[index];
        let damage = std::mem::take(&mut canvas.stale);
        // SAFETY: the mapping outlives the surface, which is dropped at the end
        // of this block, and `w * 4` is a valid stride for ARGB32.
        let painted = unsafe {
            cairo::ImageSurface::create_for_data_unsafe(
                canvas.memory.map.as_mut_ptr(),
                cairo::Format::ARgb32,
                w,
                h,
                w * 4,
            )
        }
        .and_then(|surface| {
            let cr = cairo::Context::new(&surface)?;
            cr.scale(f64::from(w) / view.w, f64::from(h) / view.h);
            let closed = !model.drawing();
            let accent = look.theme.accent;
            paint::lasso(&cr, &damage, view, model.outline(), closed, DIM, accent)?;
            drop(cr);
            surface.flush();
            Ok(())
        });
        if let Err(e) = painted {
            eprintln!("lassofind: lasso: {e}");
        }
        canvas.busy.store(true, Ordering::Relaxed);
        self.drawn = Some(bounds);
        self.part.place(
            (0, 0, view.w as i32, view.h as i32),
            Some(&canvas.buffer),
            true,
        );
        true
    }
}

/// Shared, read-only drawing resources.
struct Look<'a> {
    globals: &'a Globals,
    theme: &'a Theme,
    fonts: &'a Fonts,
    shade: &'a WlBuffer,
    accent: &'a WlBuffer,
    halo: &'a WlBuffer,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Ui {
    Capsule(usize),
    Bar(usize),
}

struct Screen {
    output: WlOutput,
    monitor: MonitorInfo,
    surface: Option<WlSurface>,
    layer: Option<ZwlrLayerSurfaceV1>,
    /// Logical size, known after the first configure.
    view: Size,
    frame: Option<Frame>,
    parts: Option<Parts>,
    /// A repaint is on its way to the screen; the next one waits for it.
    throttled: bool,
}

struct Parts {
    lasso: Lasso,
    dim: [Part; 4],
    accent: [Part; 4],
    halo: [Part; 4],
    handles: Vec<Part>,
    handle: Option<WlBuffer>,
    pill: Panel<(u32, u32)>,
    capsule: Panel<(Mode, Option<usize>)>,
    capsule_buttons: Toolbar,
    bar: Panel<Option<usize>>,
    bar_buttons: Toolbar,
    bar_at: Option<Point>,
}

impl Parts {
    fn new(
        parent: &WlSurface,
        view: Size,
        scale: f64,
        actions: &[ActionButton],
        look: &Look,
        qh: &Queue,
    ) -> Self {
        let through = look.globals.compositor.create_region(qh, ());
        // Creation order is stacking order.
        let part = || Part::new(look.globals, parent, &through, qh);
        let parts = Self {
            lasso: Lasso {
                part: part(),
                canvases: Vec::new(),
                drawn: None,
            },
            dim: std::array::from_fn(|_| part()),
            accent: std::array::from_fn(|_| part()),
            halo: std::array::from_fn(|_| part()),
            handles: HANDLES.iter().map(|_| part()).collect(),
            handle: paint::handle(scale, look.theme)
                .ok()
                .and_then(|s| upload(&s, look.globals, Release::MarkFree(Arc::default()), qh)),
            pill: Panel::new(part()),
            capsule: Panel::new(part()),
            capsule_buttons: Toolbar::capsule(view.w - 24.0, look.fonts),
            bar: Panel::new(part()),
            bar_buttons: Toolbar::actions(actions, view.w - 24.0, look.fonts),
            bar_at: None,
        };
        through.destroy();
        parts
    }

    fn capsule_at(&self, view: Size) -> Point {
        Point {
            x: ((view.w - self.capsule_buttons.size.w) / 2.0).round(),
            y: 14.0,
        }
    }

    fn hit(&self, p: Point, view: Size) -> Option<Ui> {
        let local = |at: Point| Point {
            x: p.x - at.x,
            y: p.y - at.y,
        };
        if let Some(i) = self.bar_at.and_then(|at| self.bar_buttons.hit(local(at))) {
            return Some(Ui::Bar(i));
        }
        self.capsule_buttons
            .hit(local(self.capsule_at(view)))
            .map(Ui::Capsule)
    }

    /// The pointer is on a panel, though maybe between its buttons.
    fn covers(&self, p: Point, view: Size) -> bool {
        let on = |at: Point, s: Size| Rect::new(at.x, at.y, s.w, s.h).contains(p);
        on(self.capsule_at(view), self.capsule_buttons.size)
            || self.bar_at.is_some_and(|at| on(at, self.bar_buttons.size))
    }

    /// Four strips of thickness `t` just inside `r`: left, top, right, bottom edges.
    fn strips(strips: &mut [Part; 4], r: Option<[i32; 4]>, t: i32, color: &WlBuffer) {
        let Some([l, top, r, b]) = r.filter(|r| r[2] > r[0] && r[3] > r[1]) else {
            strips.iter_mut().for_each(Part::hide);
            return;
        };
        let (w, h) = (r - l, b - top);
        let (tx, ty) = (t.min(w), t.min(h));
        let places = [
            (l, top, w, ty),
            (l, b - ty, w, ty),
            (l, top + ty, tx, h - 2 * ty),
            (r - tx, top + ty, tx, h - 2 * ty),
        ];
        for (strip, place) in strips.iter_mut().zip(places) {
            strip.place(place, Some(color), false);
        }
    }
}

impl Screen {
    fn scale(&self) -> f64 {
        self.frame
            .as_ref()
            .map_or(1.0, |f| f64::from(f.width) / self.view.w.max(1.0))
    }

    /// Brings the parts in line with the model. Positions change at once;
    /// repaints are limited to one per displayed frame, and the frame callback
    /// picks up what had to wait.
    fn update(
        &mut self,
        model: Option<&Model>,
        mode: Mode,
        hover: Option<Ui>,
        run_by_default: &Press,
        look: &Look,
        qh: &Queue,
    ) {
        let (view, scale) = (self.view, self.scale());
        let (Some(surface), Some(parts), Some(frame)) =
            (&self.surface, &mut self.parts, &self.frame)
        else {
            return;
        };
        let mut waiting = false;
        let mut painted = false;
        let selected = model.and_then(Model::rect);
        let lasso = model.filter(|m| m.outline().len() > 1);

        // Whole pixels, shared by the shade and the outline so no gap shows.
        let edges = selected.map(|r| [r.x, r.y, r.right(), r.bottom()].map(|v| v.round() as i32));
        let [w, h] = [view.w as i32, view.h as i32];
        if let Some(model) = lasso {
            if self.throttled {
                waiting = true;
            } else if parts.lasso.paint(model, view, frame, look, qh) {
                painted = true;
            } else {
                waiting = true;
            }
            parts.dim.iter_mut().for_each(Part::hide);
        } else {
            let hole = edges
                .map(|[l, t, r, b]| Rect::new(l.into(), t.into(), (r - l).into(), (b - t).into()));
            for (part, r) in parts.dim.iter_mut().zip(dim_panels(hole, view)) {
                let place = (r.x as i32, r.y as i32, r.w as i32, r.h as i32);
                part.place(place, Some(look.shade), false);
            }
            parts.lasso.hide();
        }

        let frame_edges = edges.filter(|_| lasso.is_none());
        let outer = frame_edges.map(|[l, t, r, b]| {
            [
                (l - 1).max(0),
                (t - 1).max(0),
                (r + 1).min(w),
                (b + 1).min(h),
            ]
        });
        Parts::strips(&mut parts.accent, outer, 2, look.accent);
        let inner = outer.map(|[l, t, r, b]| [l + 2, t + 2, r - 2, b - 2]);
        Parts::strips(&mut parts.halo, inner, 1, look.halo);

        let handles = model.filter(|m| m.has_handles()).and_then(Model::rect);
        for (part, kind) in parts.handles.iter_mut().zip(HANDLES) {
            match &handles {
                Some(r) => {
                    let c = kind.position(r, view);
                    let half = paint::HANDLE_SIZE.w / 2.0;
                    let at = Point {
                        x: c.x - half,
                        y: c.y - half,
                    };
                    let place = sprite_place(paint::HANDLE_SIZE, at);
                    part.place(place, parts.handle.as_ref(), false);
                }
                None => part.hide(),
            }
        }

        let hovered = match hover {
            Some(Ui::Bar(i)) => (None, Some(i)),
            Some(Ui::Capsule(i)) => (Some(i), None),
            None => (None, None),
        };
        if let Some(sel) = model.and_then(Model::committed) {
            let at = bar_position(&sel, parts.bar_buttons.size, view);
            if parts.bar.key != Some(hovered.1)
                && let Ok(sprite) =
                    parts
                        .bar_buttons
                        .draw(scale, look.theme, look.fonts, hovered.1, run_by_default)
            {
                parts.bar.painted(hovered.1, &sprite, at, look.globals, qh);
            } else {
                parts.bar.moved(at);
            }
            parts.bar_at = Some(at);
        } else {
            parts.bar.hide();
            parts.bar_at = None;
        }

        let pixels = model
            .and_then(Model::frame_rect)
            .filter(|r| r.width > 1 && r.height > 1);
        if let (Some(sel), Some(px)) = (selected, pixels) {
            let bar = parts.bar_at.map(|at| {
                let size = parts.bar_buttons.size;
                Rect::new(at.x, at.y, size.w, size.h)
            });
            let key = (px.width, px.height);
            let place = |size| pill_position(&sel, size, view, bar);
            let stale = parts.pill.key != Some(key);
            if stale
                && !self.throttled
                && let Ok(sprite) =
                    paint::size_pill(px.width, px.height, scale, look.theme, look.fonts)
            {
                let at = place(sprite.size);
                parts.pill.painted(key, &sprite, at, look.globals, qh);
                painted = true;
            } else {
                waiting |= stale;
                parts.pill.moved(place(parts.pill.size));
            }
        } else {
            parts.pill.hide();
        }

        let key = (mode, hovered.0);
        if parts.capsule.key != Some(key)
            && let Ok(sprite) = parts.capsule_buttons.draw(
                scale,
                look.theme,
                look.fonts,
                hovered.0,
                &Press::Mode(mode),
            )
        {
            let at = parts.capsule_at(view);
            parts.capsule.painted(key, &sprite, at, look.globals, qh);
        }

        // Also ask for a callback when a repaint could not even start.
        if painted || (waiting && !self.throttled) {
            surface.frame(qh, surface.id());
            self.throttled = true;
        }
        surface.commit();
    }
}

struct Repeat {
    rate: u32,
    delay: Duration,
    held: Option<(u32, Instant)>,
}

struct Session {
    screens: Vec<Screen>,
    rgbx_supported: bool,
    pointer: Option<WlPointer>,
    keyboard: Option<WlKeyboard>,
    touch: Option<WlTouch>,
    /// The finger that acts as the pointer; others are ignored.
    finger: Option<i32>,
    shapes: WpCursorShapeManagerV1,
    cursor: Option<WpCursorShapeDeviceV1>,
    enter_serial: u32,
    shape: Option<Shape>,
    pointer_at: Option<(usize, Point)>,
    pressed: Option<Ui>,
    hover: Option<Ui>,
    model: Model,
    active: usize,
    mods: Modifiers,
    repeat: Repeat,
    actions: Vec<ActionButton>,
    dirty: bool,
    first_frame: bool,
    done: Option<Option<vs_core::actions::ActionKind>>,
    started: Instant,
}

impl Session {
    fn screen_of(&self, surface: &WlSurface) -> Option<usize> {
        self.screens
            .iter()
            .position(|s| s.surface.as_ref() == Some(surface))
    }

    fn ui_at(&self, screen: usize, p: Point) -> (Option<Ui>, bool) {
        let s = &self.screens[screen];
        s.parts.as_ref().map_or((None, false), |parts| {
            (parts.hit(p, s.view), parts.covers(p, s.view))
        })
    }

    fn update_pointer(&mut self) {
        let Some((screen, p)) = self.pointer_at else {
            return;
        };
        let (hit, covered) = self.ui_at(screen, p);
        let hover = hit.filter(|_| !self.model.dragging());
        if hover != self.hover {
            self.hover = hover;
            self.dirty = true;
        }
        // During a drag the cursor keeps the shape it started with.
        if self.model.dragging() && self.shape.is_some() {
            return;
        }
        let shape = if covered {
            Shape::Default
        } else {
            let zone = if screen == self.active {
                self.model.zone(p)
            } else {
                Zone::Outside
            };
            match zone {
                Zone::Outside => Shape::Crosshair,
                Zone::Inside => Shape::Move,
                Zone::Handle(h) => match (h.dx, h.dy) {
                    (0, _) => Shape::NsResize,
                    (_, 0) => Shape::EwResize,
                    (x, y) if x == y => Shape::NwseResize,
                    _ => Shape::NeswResize,
                },
            }
        };
        if self.shape != Some(shape)
            && let Some(cursor) = &self.cursor
        {
            cursor.set_shape(self.enter_serial, shape);
            self.shape = Some(shape);
        }
    }

    fn moved(&mut self, p: Point) {
        if let Some((_, at)) = &mut self.pointer_at {
            *at = p;
        }
        if self.model.dragging() {
            self.model.motion(p);
            self.dirty = true;
        } else {
            self.update_pointer();
        }
    }

    fn pointer_left(&mut self) {
        self.pointer_at = None;
        self.dirty |= self.hover.take().is_some();
    }

    fn activate(&mut self, screen: usize) {
        if screen == self.active && !self.model.is_empty() {
            return;
        }
        self.active = screen;
        let s = &self.screens[screen];
        let frame = s.frame.as_ref().map_or(s.view, |f| Size {
            w: f.width.into(),
            h: f.height.into(),
        });
        self.model.enter_screen(s.view, frame);
    }

    fn button(&mut self, button: u32, down: bool) {
        let Some((screen, p)) = self.pointer_at else {
            return;
        };
        match (button, down) {
            (BTN_LEFT, true) => {
                let (hit, covered) = self.ui_at(screen, p);
                self.pressed = hit;
                if !covered {
                    if screen != self.active {
                        self.model.clear();
                    }
                    self.activate(screen);
                    self.model.press(p, self.mods.shift);
                }
            }
            (BTN_LEFT, false) if self.model.dragging() => self.model.release(p),
            (BTN_LEFT, false) => {
                // Like any button: press and release on the same one.
                let hit = self.ui_at(screen, p).0;
                if let Some(ui) = self.pressed.take().filter(|ui| hit == Some(*ui)) {
                    self.click(screen, ui);
                }
            }
            (BTN_RIGHT, true) if self.model.is_empty() => self.done = Some(None),
            (BTN_RIGHT, true) => self.model.clear(),
            _ => return,
        }
        self.dirty = true;
        self.update_pointer();
    }

    fn click(&mut self, screen: usize, ui: Ui) {
        let press = self.screens[screen].parts.as_ref().and_then(|p| match ui {
            Ui::Bar(i) => p.bar_buttons.press(i),
            Ui::Capsule(i) => p.capsule_buttons.press(i),
        });
        match press {
            Some(Press::Mode(mode)) => self.model.set_mode(mode),
            Some(Press::Cancel) => self.done = Some(None),
            Some(Press::Run(action)) => self.done = Some(Some(action)),
            None => {}
        }
    }

    fn key(&mut self, code: u32) {
        let selected = self.model.committed().is_some();
        let Some(command) = command(code, self.mods, &self.actions, selected) else {
            return;
        };
        match command {
            Command::Cancel => self.done = Some(None),
            Command::ToggleMode => {
                self.model.mode = match self.model.mode {
                    Mode::Rect => Mode::Lasso,
                    Mode::Lasso => Mode::Rect,
                };
            }
            Command::SelectAll => {
                // The screen in use, else the one under the pointer. The key
                // can come before the pointer has entered any screen.
                if self.model.is_empty() {
                    self.activate(self.pointer_at.map_or(self.active, |(s, _)| s));
                }
                self.model.select_all();
            }
            Command::Nudge(dx, dy) => self.model.nudge(dx, dy),
            Command::Run(action) => self.done = Some(Some(action)),
        }
        self.dirty = true;
        self.update_pointer();
    }

    /// Repeats a held arrow key. Returns the time until the next repeat.
    fn repeat_key(&mut self) -> Option<Duration> {
        let (code, at) = self.repeat.held?;
        let now = Instant::now();
        if now < at {
            return Some(at - now);
        }
        let step = Duration::from_secs(1) / self.repeat.rate.max(1);
        self.repeat.held = Some((code, now + step));
        self.key(code);
        Some(step)
    }

    fn redraw(&mut self, look: &Look, qh: &Queue) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        let default =
            primary(&self.actions).map_or(Press::Cancel, |b| Press::Run(b.action.clone()));
        let hover_screen = self.pointer_at.map(|(s, _)| s);
        for (i, screen) in self.screens.iter_mut().enumerate() {
            let model = (i == self.active).then_some(&self.model);
            let hover = self.hover.filter(|_| hover_screen == Some(i));
            screen.update(model, self.model.mode, hover, &default, look, qh);
        }
    }
}

fn layout(screens: &[Screen]) -> DisplayLayout {
    DisplayLayout {
        monitors: screens.iter().map(|s| s.monitor.clone()).collect(),
    }
}

fn capture_kwin(names: &[String], hide_own_windows: bool) -> Result<Vec<Frame>, String> {
    let kwin = KwinScreenshot::connect().map_err(|e| e.to_string())?;
    std::thread::scope(|scope| {
        let jobs: Vec<_> = names
            .iter()
            .map(|name| {
                let kwin = &kwin;
                scope.spawn(move || {
                    let shot = kwin.capture_screen(name, hide_own_windows);
                    Frame::from_shot(shot.map_err(|e| e.to_string())?)
                })
            })
            .collect();
        jobs.into_iter()
            .map(|job| {
                job.join()
                    .map_err(|_| "capture thread panicked".to_owned())?
            })
            .collect()
    })
}

/// Freezes every screen, in the order of `screens`.
fn capture(screens: &[Screen], hide_own_windows: bool) -> Result<Vec<Frame>, String> {
    let layout = layout(screens);
    if kde::enabled() {
        let names: Vec<_> = layout.monitors.iter().map(|m| m.id.0.clone()).collect();
        match capture_kwin(&names, hide_own_windows) {
            Ok(frames) => return Ok(frames),
            Err(e) => eprintln!("lassofind: {e}; using the slower screenshot portal"),
        }
        if hide_own_windows {
            // The portal cannot leave them out: let the closing animation end.
            std::thread::sleep(Duration::from_millis(200));
        }
        let frames = kde::capture(layout).map_err(|e| e.to_string())?;
        return frames.iter().map(|f| Frame::from_image(&f.image)).collect();
    }
    let frames = vs_platform::default_capturer()
        .capture_all()
        .map_err(|e| e.to_string())?;
    screens
        .iter()
        .map(|s| {
            let origin = |r: &PhysicalRect| (r.x, r.y);
            let m = &s.monitor;
            frames
                .iter()
                .find(|f| f.monitor.id == m.id)
                .or_else(|| {
                    frames
                        .iter()
                        .find(|f| origin(&f.monitor.bounds) == origin(&m.bounds))
                })
                .ok_or_else(|| tr!("no frame for monitor {}", "нет кадра монитора {}", m.id.0))
                .and_then(|f| Frame::from_image(&f.image))
        })
        .collect()
}

pub(super) fn run(
    job: &Job,
    actions: &[ActionButton],
    theme: &Theme,
    fonts: &Fonts,
) -> Result<Outcome, String> {
    let wl = |e: &dyn std::fmt::Display| format!("Wayland: {e}");
    let conn = Connection::connect_to_env().map_err(|e| wl(&e))?;
    let (list, mut queue) = registry_queue_init::<Session>(&conn).map_err(|e| wl(&e))?;
    let qh = queue.handle();
    macro_rules! bind {
        ($versions:expr) => {
            list.bind(&qh, $versions, ()).map_err(|e| wl(&e))?
        };
    }
    let globals = Globals {
        compositor: bind!(4..=5),
        subcompositor: bind!(1..=1),
        shm: bind!(1..=1),
        viewporter: bind!(1..=1),
        pixels: bind!(1..=1),
    };
    let layer_shell: ZwlrLayerShellV1 = bind!(1..=4);
    let xdg_outputs: ZxdgOutputManagerV1 = bind!(2..=3);
    let shapes: WpCursorShapeManagerV1 = bind!(1..=1);
    let _seat: WlSeat = bind!(1..=7);

    let mut session = Session {
        screens: Vec::new(),
        rgbx_supported: false,
        pointer: None,
        keyboard: None,
        touch: None,
        finger: None,
        cursor: None,
        shapes,
        enter_serial: 0,
        shape: None,
        pointer_at: None,
        pressed: None,
        hover: None,
        model: Model::default(),
        active: 0,
        mods: Modifiers::default(),
        repeat: Repeat {
            rate: 25,
            delay: Duration::from_millis(400),
            held: None,
        },
        actions: actions.to_vec(),
        dirty: true,
        first_frame: true,
        done: None,
        started: job.started,
    };

    for global in list.contents().clone_list() {
        if global.interface == WlOutput::interface().name {
            let index = session.screens.len();
            let version = global.version.min(4);
            let output: WlOutput = list.registry().bind(global.name, version, &qh, index);
            xdg_outputs.get_xdg_output(&output, &qh, index);
            session.screens.push(Screen {
                output,
                monitor: MonitorInfo {
                    id: MonitorId(String::new()),
                    name: String::new(),
                    bounds: PhysicalRect::default(),
                    scale_factor: 1.0,
                    is_primary: index == 0,
                },
                surface: None,
                layer: None,
                view: Size::default(),
                frame: None,
                parts: None,
                throttled: false,
            });
        }
    }
    queue.roundtrip(&mut session).map_err(|e| wl(&e))?;
    if session.screens.is_empty() {
        return Err(tr!(
            "No monitor found to capture",
            "Не найден ни один монитор для захвата"
        ));
    }

    // Negotiate the size while the screen is being captured. A surface without
    // a buffer is not on screen, so it cannot get into the picture.
    for (index, screen) in session.screens.iter_mut().enumerate() {
        let surface = globals.compositor.create_surface(&qh, ());
        let layer = layer_shell.get_layer_surface(
            &surface,
            Some(&screen.output),
            Layer::Overlay,
            NAMESPACE.into(),
            &qh,
            index,
        );
        layer.set_anchor(Anchor::all());
        layer.set_exclusive_zone(-1);
        layer.set_keyboard_interactivity(KeyboardInteractivity::Exclusive);
        surface.commit();
        screen.surface = Some(surface);
        screen.layer = Some(layer);
    }
    conn.flush().map_err(|e| wl(&e))?;
    super::super::trace_stage(job.started, "surfaces requested");

    let frames = capture(&session.screens, job.hide_own_windows)?;
    super::super::trace_stage(job.started, "frames captured");
    if job.cancelled() {
        return Ok(Outcome::Cancelled);
    }
    queue.roundtrip(&mut session).map_err(|e| wl(&e))?;

    let look = Look {
        globals: &globals,
        theme,
        fonts,
        shade: &globals.pixel(Rgba(0.0, 0.0, 0.0, DIM), &qh),
        accent: &globals.pixel(theme.accent, &qh),
        halo: &globals.pixel(Rgba(1.0, 1.0, 1.0, 0.72), &qh),
    };
    for (screen, mut frame) in session.screens.iter_mut().zip(frames) {
        let Some(surface) = &screen.surface else {
            continue;
        };
        if screen.view.w < 1.0 || screen.view.h < 1.0 {
            return Err(tr!(
                "monitor {} did not reply",
                "монитор {} не ответил",
                screen.monitor.id.0
            ));
        }
        let format = frame.shm_format(session.rgbx_supported);
        let size = (frame.width as i32, frame.height as i32, frame.stride as i32);
        let buffer = globals.buffer(&frame.memory, size, format, Release::Destroy, &qh);
        globals
            .viewporter
            .get_viewport(surface, &qh, ())
            .set_destination(screen.view.w as i32, screen.view.h as i32);
        surface.attach(Some(&buffer), 0, 0);
        surface.damage_buffer(0, 0, i32::MAX, i32::MAX);
        screen.frame = Some(frame);
        let scale = screen.scale();
        screen.parts = Some(Parts::new(surface, screen.view, scale, actions, &look, &qh));
        surface.frame(&qh, surface.id());
    }

    let action = event_loop(&conn, &mut queue, &mut session, job, &look).map_err(|e| wl(&e))?;
    let outcome = match (action, session.model.selection()) {
        (Some(action), Some(selection)) => {
            let screen = &session.screens[session.active];
            screen
                .frame
                .as_ref()
                .ok_or_else(|| {
                    tr!(
                        "The captured frame is already gone",
                        "Кадр монитора уже освобождён"
                    )
                })
                .and_then(|f| f.crop(&selection))
                .map(|image| Outcome::Submitted {
                    action,
                    image,
                    monitor: screen.monitor.clone(),
                })
        }
        _ => Ok(Outcome::Cancelled),
    };
    // Off the screen before the results window opens.
    for screen in &session.screens {
        if let (Some(layer), Some(surface)) = (&screen.layer, &screen.surface) {
            layer.destroy();
            surface.destroy();
        }
    }
    let _ = queue.roundtrip(&mut session);
    outcome
}

/// Runs until the user picks an action (`Some`) or cancels (`None`).
fn event_loop(
    conn: &Connection,
    queue: &mut wayland_client::EventQueue<Session>,
    session: &mut Session,
    job: &Job,
    look: &Look,
) -> Result<Option<vs_core::actions::ActionKind>, Box<dyn std::error::Error>> {
    let qh = queue.handle();
    loop {
        queue.dispatch_pending(session)?;
        let timeout = session.repeat_key();
        if let Some(done) = session.done.take() {
            return Ok(done);
        }
        // Everything read in one go becomes one commit with the latest
        // position. Not waiting for a frame callback keeps the lag minimal.
        session.redraw(look, &qh);
        match conn.flush() {
            Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
            other => other?,
        }
        let Some(guard) = queue.prepare_read() else {
            continue;
        };
        let fd = guard.connection_fd();
        let mut fds = [
            PollFd::new(&fd, PollFlags::IN),
            PollFd::new(&job.cancel, PollFlags::IN),
        ];
        let timeout = timeout.and_then(|t| Timespec::try_from(t).ok());
        match poll(&mut fds, timeout.as_ref()) {
            Err(rustix::io::Errno::INTR) => continue,
            other => other?,
        };
        let (events, cancelled) = (!fds[0].revents().is_empty(), !fds[1].revents().is_empty());
        if cancelled {
            return Ok(None);
        }
        if events {
            match guard.read() {
                Err(WaylandError::Io(e)) if e.kind() == ErrorKind::WouldBlock => {}
                other => {
                    other?;
                }
            }
        }
    }
}

// ----------------------------------------------------------------- events --

delegate_noop!(Session: WlCompositor);
delegate_noop!(Session: WlSubcompositor);
delegate_noop!(Session: WlSubsurface);
delegate_noop!(Session: WlRegion);
delegate_noop!(Session: WlShmPool);
delegate_noop!(Session: WpViewporter);
delegate_noop!(Session: WpViewport);
delegate_noop!(Session: WpSinglePixelBufferManagerV1);
delegate_noop!(Session: WpCursorShapeManagerV1);
delegate_noop!(Session: WpCursorShapeDeviceV1);
delegate_noop!(Session: ZwlrLayerShellV1);
delegate_noop!(Session: ZxdgOutputManagerV1);
delegate_noop!(Session: ignore WlSurface);

impl Dispatch<WlRegistry, GlobalListContents> for Session {
    fn event(
        _: &mut Self,
        _: &WlRegistry,
        _: wl_registry::Event,
        _: &GlobalListContents,
        _: &Connection,
        _: &Queue,
    ) {
    }
}

impl Dispatch<WlShm, ()> for Session {
    fn event(
        state: &mut Self,
        _: &WlShm,
        event: wl_shm::Event,
        (): &(),
        _: &Connection,
        _: &Queue,
    ) {
        if let wl_shm::Event::Format {
            format: WEnum::Value(Format::Xbgr8888),
        } = event
        {
            state.rgbx_supported = true;
        }
    }
}

impl Dispatch<WlBuffer, Release> for Session {
    fn event(
        _: &mut Self,
        buffer: &WlBuffer,
        event: wl_buffer::Event,
        release: &Release,
        _: &Connection,
        _: &Queue,
    ) {
        if let wl_buffer::Event::Release = event {
            match release {
                Release::Destroy => buffer.destroy(),
                Release::MarkFree(busy) => busy.store(false, Ordering::Relaxed),
            }
        }
    }
}

/// Frame callbacks. The user data is the surface they belong to.
impl Dispatch<WlCallback, wayland_client::backend::ObjectId> for Session {
    fn event(
        state: &mut Self,
        _: &WlCallback,
        event: wl_callback::Event,
        surface: &wayland_client::backend::ObjectId,
        _: &Connection,
        _: &Queue,
    ) {
        if let wl_callback::Event::Done { .. } = event {
            if std::mem::take(&mut state.first_frame) {
                super::super::trace_stage(state.started, "overlay on screen");
            }
            for s in &mut state.screens {
                if s.surface.as_ref().is_some_and(|own| own.id() == *surface) && s.throttled {
                    s.throttled = false;
                    state.dirty = true;
                }
            }
        }
    }
}

impl Dispatch<WlOutput, usize> for Session {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        index: &usize,
        _: &Connection,
        _: &Queue,
    ) {
        let monitor = &mut state.screens[*index].monitor;
        match event {
            wl_output::Event::Name { name } => monitor.id = MonitorId(name),
            wl_output::Event::Description { description } => monitor.name = description,
            wl_output::Event::Scale { factor } => monitor.scale_factor = factor.into(),
            _ => {}
        }
    }
}

impl Dispatch<ZxdgOutputV1, usize> for Session {
    fn event(
        state: &mut Self,
        _: &ZxdgOutputV1,
        event: zxdg_output_v1::Event,
        index: &usize,
        _: &Connection,
        _: &Queue,
    ) {
        let monitor = &mut state.screens[*index].monitor;
        match event {
            zxdg_output_v1::Event::LogicalPosition { x, y } => {
                monitor.bounds.x = x;
                monitor.bounds.y = y;
            }
            zxdg_output_v1::Event::LogicalSize { width, height } => {
                monitor.bounds.width = width.max(0) as u32;
                monitor.bounds.height = height.max(0) as u32;
            }
            // Compositors with wl_output < 4 name the output only here.
            zxdg_output_v1::Event::Name { name } if monitor.id.0.is_empty() => {
                monitor.id = MonitorId(name);
            }
            _ => {}
        }
    }
}

impl Dispatch<ZwlrLayerSurfaceV1, usize> for Session {
    fn event(
        state: &mut Self,
        layer: &ZwlrLayerSurfaceV1,
        event: zwlr_layer_surface_v1::Event,
        index: &usize,
        _: &Connection,
        _: &Queue,
    ) {
        match event {
            zwlr_layer_surface_v1::Event::Configure {
                serial,
                width,
                height,
            } => {
                layer.ack_configure(serial);
                let size = Size {
                    w: width.into(),
                    h: height.into(),
                };
                let screen = &mut state.screens[*index];
                if screen.parts.is_none() {
                    screen.view = size;
                } else if screen.view != size {
                    // The monitor changed: the frozen frame no longer matches it.
                    state.done = Some(None);
                }
            }
            zwlr_layer_surface_v1::Event::Closed => state.done = Some(None),
            _ => {}
        }
    }
}

impl Dispatch<WlSeat, ()> for Session {
    fn event(
        state: &mut Self,
        seat: &WlSeat,
        event: wl_seat::Event,
        (): &(),
        _: &Connection,
        qh: &Queue,
    ) {
        if let wl_seat::Event::Capabilities {
            capabilities: WEnum::Value(caps),
        } = event
        {
            if caps.contains(wl_seat::Capability::Pointer) && state.pointer.is_none() {
                let pointer = seat.get_pointer(qh, ());
                state.cursor = Some(state.shapes.get_pointer(&pointer, qh, ()));
                state.pointer = Some(pointer);
            }
            if caps.contains(wl_seat::Capability::Keyboard) && state.keyboard.is_none() {
                state.keyboard = Some(seat.get_keyboard(qh, ()));
            }
            if caps.contains(wl_seat::Capability::Touch) && state.touch.is_none() {
                state.touch = Some(seat.get_touch(qh, ()));
            }
        }
    }
}

impl Dispatch<WlPointer, ()> for Session {
    fn event(
        state: &mut Self,
        _: &WlPointer,
        event: wl_pointer::Event,
        (): &(),
        _: &Connection,
        _: &Queue,
    ) {
        match event {
            wl_pointer::Event::Enter {
                serial,
                surface,
                surface_x: x,
                surface_y: y,
            } => {
                state.enter_serial = serial;
                state.shape = None;
                state.pointer_at = state.screen_of(&surface).map(|s| (s, Point { x, y }));
                state.update_pointer();
            }
            wl_pointer::Event::Leave { .. } => state.pointer_left(),
            wl_pointer::Event::Motion {
                surface_x: x,
                surface_y: y,
                ..
            } => state.moved(Point { x, y }),
            wl_pointer::Event::Button {
                button,
                state: WEnum::Value(pressed),
                ..
            } => state.button(button, pressed == wl_pointer::ButtonState::Pressed),
            _ => {}
        }
    }
}

/// The first finger acts as the left mouse button.
impl Dispatch<WlTouch, ()> for Session {
    fn event(
        state: &mut Self,
        _: &WlTouch,
        event: wl_touch::Event,
        (): &(),
        _: &Connection,
        _: &Queue,
    ) {
        match event {
            wl_touch::Event::Down {
                surface, id, x, y, ..
            } if state.finger.is_none() => {
                state.finger = Some(id);
                state.pointer_at = state.screen_of(&surface).map(|s| (s, Point { x, y }));
                state.button(BTN_LEFT, true);
            }
            wl_touch::Event::Motion { id, x, y, .. } if state.finger == Some(id) => {
                state.moved(Point { x, y });
            }
            wl_touch::Event::Up { id, .. } if state.finger == Some(id) => {
                state.button(BTN_LEFT, false);
                state.finger = None;
                state.pointer_left();
            }
            // The compositor took the gesture over: end the drag, click nothing.
            wl_touch::Event::Cancel if state.finger.take().is_some() => {
                state.pressed = None;
                if state.model.dragging() {
                    state.button(BTN_LEFT, false);
                }
                state.pointer_left();
            }
            _ => {}
        }
    }
}

impl Dispatch<WlKeyboard, ()> for Session {
    fn event(
        state: &mut Self,
        _: &WlKeyboard,
        event: wl_keyboard::Event,
        (): &(),
        _: &Connection,
        _: &Queue,
    ) {
        const ARROWS: [u32; 4] = [103, 105, 106, 108];
        match event {
            wl_keyboard::Event::Key {
                key,
                state: WEnum::Value(wl_keyboard::KeyState::Pressed),
                ..
            } => {
                state.key(key);
                let repeats = ARROWS.contains(&key) && state.repeat.rate > 0;
                state.repeat.held = repeats.then(|| (key, Instant::now() + state.repeat.delay));
            }
            wl_keyboard::Event::Key { key, .. } => {
                if state.repeat.held.is_some_and(|(held, _)| held == key) {
                    state.repeat.held = None;
                }
            }
            wl_keyboard::Event::Leave { .. } => state.repeat.held = None,
            // Real modifiers keep these bits in every XKB keymap; Alt and
            // Super are Mod1 and Mod4 by convention.
            wl_keyboard::Event::Modifiers { mods_depressed, .. } => {
                let bit = |n: u32| mods_depressed & (1 << n) != 0;
                state.mods = Modifiers {
                    shift: bit(0),
                    ctrl: bit(2),
                    alt: bit(3),
                    logo: bit(6),
                };
            }
            wl_keyboard::Event::RepeatInfo { rate, delay } => {
                state.repeat.rate = rate.max(0) as u32;
                state.repeat.delay = Duration::from_millis(delay.max(0) as u64);
            }
            _ => {}
        }
    }
}
