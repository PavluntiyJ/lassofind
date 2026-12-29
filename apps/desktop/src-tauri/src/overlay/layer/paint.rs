//! Cairo/Pango drawing of the overlay's small panels. Every function returns
//! a finished premultiplied ARGB image; nothing here talks to Wayland.

use std::f64::consts::{FRAC_PI_2, PI};

use crate::i18n::tr;
use gtk::cairo::{self, Context, FillRule, Format, ImageSurface};
use gtk::pango;
use pangocairo::functions as pc;
use vs_core::actions::{ActionButton, ActionKind};

use super::scene::{Mode, Point, Rect, Size};

/// Transparent room for the shadow around a panel.
pub(super) const SHADOW: f64 = 12.0;
const RADIUS: f64 = 8.0;
const RADIUS_SMALL: f64 = 4.0;
const BUTTON_H: f64 = 32.0;
const ICON: f64 = 16.0;
const FONT: &str = "Segoe UI Variable Text, Segoe UI, system-ui, Sans";
const MONO: &str = "Cascadia Code, monospace";

type Result<T = ()> = std::result::Result<T, cairo::Error>;

#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Rgba(pub f64, pub f64, pub f64, pub f64);

impl Rgba {
    fn apply(self, cr: &Context) {
        cr.set_source_rgba(self.0, self.1, self.2, self.3);
    }
}

#[derive(Debug, Clone, Copy)]
pub(super) struct Theme {
    pub accent: Rgba,
    on_accent: Rgba,
    panel: Rgba,
    border: Rgba,
    text: Rgba,
    muted: Rgba,
    hover: Rgba,
}

impl Theme {
    // The panel is almost opaque: a subsurface cannot blur what is behind it.
    pub fn new(dark: bool) -> Self {
        let ink = |a| {
            if dark {
                Rgba(1.0, 1.0, 1.0, a)
            } else {
                Rgba(0.0, 0.0, 0.0, a)
            }
        };
        if dark {
            Self {
                accent: Rgba(0.376, 0.804, 1.0, 1.0),
                on_accent: Rgba(0.0, 0.0, 0.0, 1.0),
                panel: Rgba(0.172, 0.172, 0.172, 0.96),
                border: ink(0.14),
                text: ink(1.0),
                muted: ink(0.786),
                hover: ink(0.08),
            }
        } else {
            Self {
                accent: Rgba(0.0, 0.373, 0.722, 1.0),
                on_accent: Rgba(1.0, 1.0, 1.0, 1.0),
                panel: Rgba(0.973, 0.973, 0.973, 0.97),
                border: ink(0.1),
                text: ink(0.9),
                muted: ink(0.62),
                hover: ink(0.05),
            }
        }
    }
}

/// A drawn panel. `size` excludes the shadow, the image includes it.
#[derive(Debug)]
pub(super) struct Sprite {
    pub image: ImageSurface,
    pub size: Size,
}

fn canvas(size: Size, scale: f64) -> Result<(ImageSurface, Context)> {
    let px = |v: f64| ((v + 2.0 * SHADOW) * scale).ceil() as i32;
    let image = ImageSurface::create(Format::ARgb32, px(size.w), px(size.h))?;
    let cr = Context::new(&image)?;
    cr.scale(scale, scale);
    cr.translate(SHADOW, SHADOW);
    Ok((image, cr))
}

fn rounded(cr: &Context, r: &Rect, radius: f64) {
    cr.new_sub_path();
    cr.arc(r.right() - radius, r.y + radius, radius, -FRAC_PI_2, 0.0);
    cr.arc(
        r.right() - radius,
        r.bottom() - radius,
        radius,
        0.0,
        FRAC_PI_2,
    );
    cr.arc(r.x + radius, r.bottom() - radius, radius, FRAC_PI_2, PI);
    cr.arc(r.x + radius, r.y + radius, radius, PI, PI + FRAC_PI_2);
    cr.close_path();
}

fn panel(cr: &Context, size: Size, radius: f64, theme: &Theme) -> Result {
    let r = Rect::new(0.0, 0.0, size.w, size.h);
    // Stacked outlines approximate a soft shadow.
    for i in 1..=8 {
        let grow = f64::from(i);
        rounded(cr, &r.inflated(grow), radius + grow);
        Rgba(0.0, 0.0, 0.0, 0.035).apply(cr);
        cr.fill()?;
    }
    // Cut the shadow out below the panel, so its colour stays exact.
    rounded(cr, &r, radius);
    cr.set_operator(cairo::Operator::Source);
    theme.panel.apply(cr);
    cr.fill()?;
    cr.set_operator(cairo::Operator::Over);
    rounded(cr, &r.inflated(-0.5), radius - 0.5);
    theme.border.apply(cr);
    cr.set_line_width(1.0);
    cr.stroke()
}

/// Text shaping and font lookup, kept between captures.
#[derive(Debug)]
pub(super) struct Fonts {
    context: pango::Context,
    ui: pango::FontDescription,
    badge: pango::FontDescription,
    mono: pango::FontDescription,
}

impl Fonts {
    pub fn new() -> Self {
        use pango::prelude::FontMapExt;
        let font = |family: &str, px: f64| {
            let mut d = pango::FontDescription::new();
            d.set_family(family);
            d.set_absolute_size(px * f64::from(pango::SCALE));
            d
        };
        let mut badge = font(FONT, 12.0);
        badge.set_weight(pango::Weight::Semibold);
        Self {
            context: pangocairo::FontMap::default().create_context(),
            ui: font(FONT, 14.0),
            badge,
            mono: font(MONO, 12.0),
        }
    }

    fn layout(&self, font: &pango::FontDescription, text: &str) -> (pango::Layout, Size) {
        let layout = pango::Layout::new(&self.context);
        layout.set_font_description(Some(font));
        layout.set_text(text);
        let (w, h) = layout.pixel_size();
        let size = Size {
            w: f64::from(w),
            h: f64::from(h),
        };
        (layout, size)
    }

    fn draw(&self, cr: &Context, font: &pango::FontDescription, text: &str, x: f64, mid: f64) {
        let (layout, size) = self.layout(font, text);
        cr.move_to(x, (mid - size.h / 2.0).round());
        pc::show_layout(cr, &layout);
    }

    fn badge_width(&self, key: &str) -> f64 {
        (self.layout(&self.badge, key).1.w + 10.0).max(18.0)
    }

    fn draw_badge(&self, cr: &Context, key: &str, x: f64, mid: f64, ink: Rgba) -> Result {
        let w = self.badge_width(key);
        rounded(cr, &Rect::new(x, mid - 9.0, w, 18.0), 3.0);
        Rgba(ink.0, ink.1, ink.2, 0.14).apply(cr);
        cr.fill()?;
        ink.apply(cr);
        let text = self.layout(&self.badge, key).1.w;
        self.draw(cr, &self.badge, key, x + (w - text) / 2.0, mid);
        Ok(())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Icon {
    Frame,
    Lasso,
    Lens,
    Yandex,
    Bing,
    Sauce,
    Eye,
    Search,
    Copy,
    Ocr,
    Translate,
}

/// Same 16×16 line icons as the webview overlay.
fn icon(cr: &Context, kind: Icon, x: f64, mid: f64) -> Result {
    cr.save()?;
    // Text leaves a current point, which an arc would connect to.
    cr.new_path();
    cr.translate(x, mid - ICON / 2.0);
    cr.scale(ICON / 16.0, ICON / 16.0);
    cr.set_line_width(1.5);
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    let line = |points: &[(f64, f64)]| {
        cr.new_sub_path();
        for (x, y) in points {
            cr.line_to(*x, *y);
        }
    };
    match kind {
        Icon::Frame => {
            cr.set_line_cap(cairo::LineCap::Butt);
            cr.set_dash(&[2.5, 1.8], 0.0);
            rounded(cr, &Rect::new(2.5, 3.0, 11.0, 10.0), 1.5);
        }
        Icon::Lasso => {
            cr.move_to(5.0, 12.0);
            cr.curve_to(2.8, 11.2, 2.0, 8.8, 3.0, 6.6);
            cr.curve_to(4.2, 4.0, 7.4, 2.9, 10.1, 4.0);
            cr.curve_to(12.6, 5.0, 13.5, 7.7, 12.1, 9.9);
            cr.curve_to(11.1, 11.5, 9.1, 12.2, 7.3, 11.8);
            cr.new_sub_path();
            cr.arc(5.2, 12.0, 1.4, 0.0, 2.0 * PI);
        }
        Icon::Lens => {
            cr.set_line_width(1.7);
            line(&[(2., 6.), (2., 4.)]);
            cr.arc(4., 4., 2., PI, PI + FRAC_PI_2);
            cr.line_to(6., 2.);
            line(&[(10., 2.), (12., 2.)]);
            cr.arc(12., 4., 2., -FRAC_PI_2, 0.);
            cr.line_to(14., 6.);
            line(&[(2., 10.), (2., 12.)]);
            cr.arc_negative(4., 12., 2., PI, FRAC_PI_2);
            cr.line_to(6., 14.);
            cr.new_sub_path();
            cr.arc(8., 8., 2.4, 0., 2. * PI);
            cr.stroke()?;
            cr.arc(13., 13., 1.5, 0., 2. * PI);
            cr.fill()?;
        }
        Icon::Yandex => {
            cr.set_line_width(1.7);
            line(&[(11., 14.), (11., 2.), (8., 2.)]);
            cr.arc_negative(8., 5.5, 3.5, -FRAC_PI_2, -PI - FRAC_PI_2);
            cr.line_to(11., 9.);
            line(&[(8., 9.), (4., 14.)]);
        }
        Icon::Bing => {
            line(&[
                (4., 2.),
                (4., 12.),
                (7., 14.),
                (13., 10.),
                (12., 7.),
                (8., 5.),
                (10., 9.),
                (4., 12.),
            ]);
            cr.close_path();
        }
        Icon::Sauce => {
            cr.move_to(12., 4.);
            cr.curve_to(10., 1., 4., 2., 4., 5.);
            cr.curve_to(4., 9., 12., 7., 12., 11.);
            cr.curve_to(12., 14., 6., 15., 4., 12.);
        }
        Icon::Eye => {
            cr.move_to(1., 8.);
            cr.curve_to(5.67, 1.33, 10.33, 1.33, 15., 8.);
            cr.curve_to(10.33, 14.67, 5.67, 14.67, 1., 8.);
            cr.close_path();
            cr.new_sub_path();
            cr.arc(8., 8., 2., 0., 2. * PI);
        }
        Icon::Search => {
            cr.arc(7.0, 7.0, 4.0, 0.0, 2.0 * PI);
            line(&[(10.2, 10.2), (13.0, 13.0)]);
        }
        Icon::Copy => {
            rounded(cr, &Rect::new(5.0, 4.5, 8.0, 9.0), 1.3);
            line(&[(3.0, 11.0), (3.0, 2.5), (10.0, 2.5)]);
        }
        Icon::Ocr => {
            line(&[(3.0, 4.5), (13.0, 4.5)]);
            line(&[(8.0, 4.5), (8.0, 12.0)]);
            line(&[(5.5, 12.0), (10.5, 12.0)]);
        }
        Icon::Translate => {
            line(&[(2.5, 4.5), (8.5, 4.5)]);
            line(&[(5.5, 3.0), (5.5, 4.5)]);
            cr.move_to(4.0, 4.5);
            cr.curve_to(4.4, 6.7, 5.8, 8.3, 7.8, 9.1);
            cr.move_to(7.0, 4.5);
            cr.curve_to(6.6, 6.3, 5.5, 7.9, 3.8, 8.9);
            line(&[(9.2, 13.0), (11.3, 8.0), (13.4, 13.0)]);
            line(&[(9.8, 11.4), (12.8, 11.4)]);
        }
    }
    cr.stroke()?;
    cr.restore()
}

// ---------------------------------------------------------------- toolbar --

#[derive(Debug, Clone, PartialEq)]
pub(super) enum Press {
    Mode(Mode),
    Cancel,
    Run(ActionKind),
}

#[derive(Debug)]
struct Item {
    press: Press,
    icon: Option<Icon>,
    label: String,
    badge: Option<String>,
    divider: bool,
    area: Rect,
}

/// A row of buttons that wraps on narrow screens. Coordinates are relative
/// to the panel without its shadow.
#[derive(Debug)]
pub(super) struct Toolbar {
    items: Vec<Item>,
    pub size: Size,
}

impl Toolbar {
    fn arrange(mut items: Vec<Item>, pad: f64, max_width: f64, fonts: &Fonts) -> Self {
        const GAP: f64 = 4.0;
        let (mut x, mut y, mut width) = (pad, pad, 0.0_f64);
        for item in &mut items {
            let mut w = 22.0;
            let mut parts = 0.0;
            if item.icon.is_some() {
                w += ICON;
                parts += 1.0;
            }
            if !item.label.is_empty() {
                w += fonts.layout(&fonts.ui, &item.label).1.w;
                parts += 1.0;
            }
            if let Some(key) = &item.badge {
                w += fonts.badge_width(key);
                parts += 1.0;
            }
            w += 6.0 * (parts - 1.0_f64).max(0.0);
            if item.divider {
                x += 7.0;
            }
            if x > pad && x + w + pad > max_width {
                x = pad;
                y += BUTTON_H + GAP;
                item.divider = false;
            }
            item.area = Rect::new(x, y, w, BUTTON_H);
            x += w + GAP;
            width = width.max(item.area.right() + pad);
        }
        Self {
            items,
            size: Size {
                w: width.ceil(),
                h: y + BUTTON_H + pad,
            },
        }
    }

    pub fn actions(actions: &[ActionButton], max_width: f64, fonts: &Fonts) -> Self {
        let mut after_search = false;
        let items = actions
            .iter()
            .map(|b| {
                let icon = match &b.action {
                    ActionKind::Search { engine_id } => match engine_id.as_str() {
                        "google_lens" => Icon::Lens,
                        "yandex" => Icon::Yandex,
                        "bing" => Icon::Bing,
                        "saucenao" => Icon::Sauce,
                        "tineye" => Icon::Eye,
                        _ => Icon::Search,
                    },
                    ActionKind::CopyImage => Icon::Copy,
                    ActionKind::Ocr => Icon::Ocr,
                    ActionKind::Translate => Icon::Translate,
                };
                let search = matches!(b.action, ActionKind::Search { .. });
                let divider = after_search && !search;
                after_search = search;
                Item {
                    press: Press::Run(b.action.clone()),
                    icon: Some(icon),
                    label: b.label.clone(),
                    badge: b.shortcut.clone(),
                    divider,
                    area: Rect::default(),
                }
            })
            .collect();
        Self::arrange(items, 5.0, max_width, fonts)
    }

    pub fn capsule(max_width: f64, fonts: &Fonts) -> Self {
        let item = |press, icon, label: &str, badge: Option<&str>| Item {
            press,
            icon,
            label: label.into(),
            badge: badge.map(Into::into),
            divider: badge.is_some(),
            area: Rect::default(),
        };
        let items = vec![
            item(
                Press::Mode(Mode::Rect),
                Some(Icon::Frame),
                &tr!("Rectangle", "Рамка"),
                None,
            ),
            item(
                Press::Mode(Mode::Lasso),
                Some(Icon::Lasso),
                &tr!("Lasso", "Обводка"),
                None,
            ),
            item(Press::Cancel, None, "", Some("Esc")),
        ];
        Self::arrange(items, 4.0, max_width, fonts)
    }

    pub fn hit(&self, p: Point) -> Option<usize> {
        self.items.iter().position(|i| i.area.contains(p))
    }

    pub fn press(&self, index: usize) -> Option<Press> {
        self.items.get(index).map(|i| i.press.clone())
    }

    /// `active` is drawn in the accent colour.
    pub fn draw(
        &self,
        scale: f64,
        theme: &Theme,
        fonts: &Fonts,
        hover: Option<usize>,
        active: &Press,
    ) -> Result<Sprite> {
        let (image, cr) = canvas(self.size, scale)?;
        panel(&cr, self.size, RADIUS, theme)?;
        for (index, item) in self.items.iter().enumerate() {
            let (a, mid) = (&item.area, item.area.y + BUTTON_H / 2.0);
            if item.divider {
                cr.rectangle(a.x - 6.0, mid - 10.0, 1.0, 20.0);
                theme.border.apply(&cr);
                cr.fill()?;
            }
            let is_active = item.press == *active;
            let fill = match (is_active, hover == Some(index)) {
                (true, false) => Some(theme.accent),
                (true, true) => Some(Rgba(theme.accent.0, theme.accent.1, theme.accent.2, 0.88)),
                (false, true) => Some(theme.hover),
                (false, false) => None,
            };
            if let Some(fill) = fill {
                rounded(&cr, a, RADIUS_SMALL);
                fill.apply(&cr);
                cr.fill()?;
            }
            let ink = if is_active {
                theme.on_accent
            } else if matches!(item.press, Press::Run(_)) || hover == Some(index) {
                theme.text
            } else {
                theme.muted
            };
            let mut x = a.x + 11.0;
            ink.apply(&cr);
            if let Some(kind) = item.icon {
                icon(&cr, kind, x, mid)?;
                x += ICON + 6.0;
            }
            if !item.label.is_empty() {
                fonts.draw(&cr, &fonts.ui, &item.label, x, mid);
                x += fonts.layout(&fonts.ui, &item.label).1.w + 6.0;
            }
            if let Some(key) = &item.badge {
                fonts.draw_badge(&cr, key, x, mid, ink)?;
            }
        }
        Ok(Sprite {
            image,
            size: self.size,
        })
    }
}

/// "640 × 480" next to the selection.
pub(super) fn size_pill(
    w: u32,
    h: u32,
    scale: f64,
    theme: &Theme,
    fonts: &Fonts,
) -> Result<Sprite> {
    let text = format!("{w} × {h}");
    let size = Size {
        w: fonts.layout(&fonts.mono, &text).1.w + 18.0,
        h: 24.0,
    };
    let (image, cr) = canvas(size, scale)?;
    panel(&cr, size, RADIUS_SMALL, theme)?;
    theme.text.apply(&cr);
    fonts.draw(&cr, &fonts.mono, &text, 9.0, 12.0);
    Ok(Sprite { image, size })
}

pub(super) const HANDLE_SIZE: Size = Size { w: 10.0, h: 10.0 };

pub(super) fn handle(scale: f64, theme: &Theme) -> Result<Sprite> {
    let (image, cr) = canvas(HANDLE_SIZE, scale)?;
    for (radius, color) in [
        (6.5, Rgba(0.0, 0.0, 0.0, 0.15)),
        (5.8, Rgba(0.0, 0.0, 0.0, 0.25)),
        (5.0, theme.accent),
        (3.0, Rgba(1.0, 1.0, 1.0, 1.0)),
    ] {
        cr.arc(5.0, 5.0, radius, 0.0, 2.0 * PI);
        color.apply(&cr);
        cr.fill()?;
    }
    Ok(Sprite {
        image,
        size: HANDLE_SIZE,
    })
}

/// Repaints `damage` of the full-screen lasso layer: shade outside the closed
/// outline, stroke on top. Logical units; `cr` is already scaled.
pub(super) fn lasso(
    cr: &Context,
    damage: &Rect,
    view: Size,
    outline: &[Point],
    closed: bool,
    dim: f64,
    accent: Rgba,
) -> Result {
    cr.save()?;
    cr.rectangle(damage.x, damage.y, damage.w, damage.h);
    cr.clip();
    cr.set_operator(cairo::Operator::Source);
    Rgba(0.0, 0.0, 0.0, 0.0).apply(cr);
    cr.paint()?;
    cr.set_operator(cairo::Operator::Over);
    let path = || {
        cr.new_path();
        for p in outline {
            cr.line_to(p.x, p.y);
        }
    };
    path();
    cr.close_path();
    cr.rectangle(0.0, 0.0, view.w, view.h);
    cr.set_fill_rule(FillRule::EvenOdd);
    Rgba(0.0, 0.0, 0.0, dim).apply(cr);
    cr.fill()?;
    path();
    if closed {
        cr.close_path();
    }
    cr.set_line_width(2.0);
    cr.set_line_join(cairo::LineJoin::Round);
    accent.apply(cr);
    cr.stroke()?;
    cr.restore()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn search_icons_keep_one_divider_before_local_actions() {
        let fonts = Fonts::new();
        let mut actions: Vec<_> = [
            "google_lens",
            "yandex",
            "bing",
            "saucenao",
            "tineye",
            "other",
        ]
        .into_iter()
        .map(|id| ActionButton {
            label: id.into(),
            action: ActionKind::Search {
                engine_id: vs_core::engines::EngineId(id.into()),
            },
            shortcut: None,
        })
        .collect();
        actions.push(ActionButton {
            label: "Copy".into(),
            action: ActionKind::CopyImage,
            shortcut: None,
        });
        let bar = Toolbar::actions(&actions, 2000., &fonts);
        assert!(bar.items[6].divider);
        assert_eq!(bar.items.iter().filter(|item| item.divider).count(), 1);
        assert_eq!(bar.items[5].icon, Some(Icon::Search));
        for dark in [true, false] {
            bar.draw(
                1.0,
                &Theme::new(dark),
                &fonts,
                None,
                &Press::Run(actions[0].action.clone()),
            )
            .unwrap();
        }
    }

    #[test]
    fn toolbar_wraps_and_every_button_is_clickable() {
        let fonts = Fonts::new();
        let actions: Vec<_> = (1..=8)
            .map(|i| ActionButton {
                label: format!("Button {i}"),
                action: ActionKind::Ocr,
                shortcut: Some(i.to_string()),
            })
            .collect();
        let wide = Toolbar::actions(&actions, 5000.0, &fonts);
        let narrow = Toolbar::actions(&actions, 400.0, &fonts);
        assert!(narrow.size.w <= 400.0 && narrow.size.h > wide.size.h);
        for (index, item) in narrow.items.iter().enumerate() {
            let centre = Point {
                x: item.area.x + item.area.w / 2.0,
                y: item.area.y + item.area.h / 2.0,
            };
            assert_eq!(narrow.hit(centre), Some(index));
        }
        let theme = Theme::new(true);
        let sprite = narrow
            .draw(1.5, &theme, &fonts, Some(0), &Press::Cancel)
            .unwrap();
        assert!(f64::from(sprite.image.width()) >= narrow.size.w * 1.5);
    }
}
