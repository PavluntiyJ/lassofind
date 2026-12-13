//! Coordinates, monitors and selections.
//!
//! Convention: the core works in **physical pixels of the virtual desktop**.
//! Origins may be negative (a monitor left of or above the primary one).
//! Conversion to logical (DPI-scaled) units happens only at the UI boundary.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
pub struct PhysicalPoint {
    pub x: i32,
    pub y: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
pub struct PhysicalRect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

impl PhysicalRect {
    pub const fn new(x: i32, y: i32, width: u32, height: u32) -> Self {
        Self {
            x,
            y,
            width,
            height,
        }
    }

    /// Exclusive right edge, computed in i64 to avoid overflow.
    pub fn right(&self) -> i64 {
        i64::from(self.x) + i64::from(self.width)
    }

    pub fn bottom(&self) -> i64 {
        i64::from(self.y) + i64::from(self.height)
    }

    pub fn is_empty(&self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn contains(&self, p: PhysicalPoint) -> bool {
        let (px, py) = (i64::from(p.x), i64::from(p.y));
        px >= i64::from(self.x)
            && py >= i64::from(self.y)
            && px < self.right()
            && py < self.bottom()
    }

    pub fn intersection(&self, other: &Self) -> Option<Self> {
        let left = i64::from(self.x).max(i64::from(other.x));
        let top = i64::from(self.y).max(i64::from(other.y));
        let right = self.right().min(other.right());
        let bottom = self.bottom().min(other.bottom());
        (right > left && bottom > top).then(|| Self {
            x: left as i32,
            y: top as i32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        })
    }

    /// Smallest rectangle containing both.
    pub fn union(&self, other: &Self) -> Self {
        let left = i64::from(self.x).min(i64::from(other.x));
        let top = i64::from(self.y).min(i64::from(other.y));
        let right = self.right().max(other.right());
        let bottom = self.bottom().max(other.bottom());
        Self {
            x: left as i32,
            y: top as i32,
            width: (right - left) as u32,
            height: (bottom - top) as u32,
        }
    }

    /// Same rectangle expressed relative to `origin`.
    pub fn relative_to(&self, origin: PhysicalPoint) -> Self {
        Self {
            x: self.x - origin.x,
            y: self.y - origin.y,
            ..*self
        }
    }
}

/// Stable monitor key. Built from the OS device/connector name, never from
/// an enumeration index, so hot-plugging does not reshuffle windows.
#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(transparent)]
pub struct MonitorId(pub String);

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct MonitorInfo {
    pub id: MonitorId,
    /// Human-readable name for settings/diagnostics.
    pub name: String,
    /// Physical-pixel bounds on the virtual desktop.
    pub bounds: PhysicalRect,
    /// DPI scale (1.0 = 96 DPI on Windows).
    pub scale_factor: f64,
    pub is_primary: bool,
}

impl MonitorInfo {
    /// Same physical placement and scale (ignores the name).
    pub fn same_geometry(&self, other: &Self) -> bool {
        self.bounds == other.bounds
            && (self.scale_factor - other.scale_factor).abs() < 1e-3
            && self.is_primary == other.is_primary
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct DisplayLayout {
    pub monitors: Vec<MonitorInfo>,
}

/// What changed between two display layouts.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct LayoutDiff {
    pub added: Vec<MonitorInfo>,
    pub removed: Vec<MonitorId>,
    /// Monitors whose bounds, scale or primary flag changed.
    pub changed: Vec<MonitorInfo>,
}

impl LayoutDiff {
    pub fn is_empty(&self) -> bool {
        self.added.is_empty() && self.removed.is_empty() && self.changed.is_empty()
    }
}

impl DisplayLayout {
    pub fn get(&self, id: &MonitorId) -> Option<&MonitorInfo> {
        self.monitors.iter().find(|m| &m.id == id)
    }

    /// Bounding box of all monitors.
    pub fn virtual_bounds(&self) -> Option<PhysicalRect> {
        self.monitors
            .iter()
            .map(|m| m.bounds)
            .reduce(|acc, b| acc.union(&b))
    }

    pub fn monitor_at(&self, p: PhysicalPoint) -> Option<&MonitorInfo> {
        self.monitors.iter().find(|m| m.bounds.contains(p))
    }

    /// Changes needed to go from `self` (current pool) to `next`.
    pub fn diff(&self, next: &Self) -> LayoutDiff {
        let mut diff = LayoutDiff::default();
        for m in &next.monitors {
            match self.get(&m.id) {
                None => diff.added.push(m.clone()),
                Some(old) if !old.same_geometry(m) => diff.changed.push(m.clone()),
                Some(_) => {}
            }
        }
        for m in &self.monitors {
            if next.get(&m.id).is_none() {
                diff.removed.push(m.id.clone());
            }
        }
        diff
    }
}

/// A user selection, in physical pixels **relative to the captured frame**
/// of one monitor (top-left of the monitor is 0,0).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[cfg_attr(feature = "codegen", derive(ts_rs::TS, schemars::JsonSchema))]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Selection {
    Rect {
        rect: PhysicalRect,
    },
    /// Free-form outline; implicitly closed.
    Lasso {
        points: Vec<PhysicalPoint>,
    },
}

/// Selections smaller than this on either side are treated as a click.
pub const MIN_SELECTION_SIDE: u32 = 4;

impl Selection {
    pub fn bounding_rect(&self) -> Option<PhysicalRect> {
        match self {
            Self::Rect { rect } => (!rect.is_empty()).then_some(*rect),
            Self::Lasso { points } => {
                if points.len() < 3 {
                    return None;
                }
                let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
                for p in points {
                    x0 = x0.min(p.x);
                    y0 = y0.min(p.y);
                    x1 = x1.max(p.x);
                    y1 = y1.max(p.y);
                }
                let r = PhysicalRect {
                    x: x0,
                    y: y0,
                    width: x1.abs_diff(x0) + 1,
                    height: y1.abs_diff(y0) + 1,
                };
                Some(r)
            }
        }
    }

    /// Bounding box clipped to a `width`×`height` frame, or `None` if the
    /// result is too small to search.
    pub fn crop_rect(&self, width: u32, height: u32) -> Option<PhysicalRect> {
        let frame = PhysicalRect::new(0, 0, width, height);
        let r = self.bounding_rect()?.intersection(&frame)?;
        (r.width >= MIN_SELECTION_SIDE && r.height >= MIN_SELECTION_SIDE).then_some(r)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mon(id: &str, x: i32, y: i32, w: u32, h: u32, scale: f64) -> MonitorInfo {
        MonitorInfo {
            id: MonitorId(id.into()),
            name: id.into(),
            bounds: PhysicalRect::new(x, y, w, h),
            scale_factor: scale,
            is_primary: x == 0 && y == 0,
        }
    }

    #[test]
    fn virtual_bounds_with_negative_origin() {
        let layout = DisplayLayout {
            monitors: vec![
                mon("A", 0, 0, 2560, 1440, 1.0),
                mon("B", -1920, 200, 1920, 1080, 1.25),
            ],
        };
        assert_eq!(
            layout.virtual_bounds(),
            Some(PhysicalRect::new(-1920, 0, 4480, 1440))
        );
        assert_eq!(
            layout
                .monitor_at(PhysicalPoint { x: -1, y: 500 })
                .map(|m| m.id.0.as_str()),
            Some("B")
        );
        assert!(layout.monitor_at(PhysicalPoint { x: -1, y: 100 }).is_none());
    }

    #[test]
    fn diff_detects_hotplug_and_dpi_change() {
        let before = DisplayLayout {
            monitors: vec![
                mon("A", 0, 0, 2560, 1440, 1.0),
                mon("B", 2560, 0, 2560, 1440, 1.0),
            ],
        };
        let after = DisplayLayout {
            monitors: vec![
                mon("A", 0, 0, 2560, 1440, 1.5),
                mon("C", -1920, 0, 1920, 1080, 1.0),
            ],
        };
        let d = before.diff(&after);
        assert_eq!(d.added.len(), 1);
        assert_eq!(d.added[0].id.0, "C");
        assert_eq!(d.removed, vec![MonitorId("B".into())]);
        assert_eq!(d.changed.len(), 1);
        assert!(before.diff(&before).is_empty());
    }

    #[test]
    fn selection_crop_is_clipped_and_rejects_clicks() {
        let sel = Selection::Rect {
            rect: PhysicalRect::new(-10, -10, 50, 50),
        };
        assert_eq!(
            sel.crop_rect(100, 100),
            Some(PhysicalRect::new(0, 0, 40, 40))
        );
        let click = Selection::Rect {
            rect: PhysicalRect::new(5, 5, 2, 2),
        };
        assert_eq!(click.crop_rect(100, 100), None);
        let lasso = Selection::Lasso {
            points: vec![
                PhysicalPoint { x: 10, y: 10 },
                PhysicalPoint { x: 30, y: 12 },
                PhysicalPoint { x: 20, y: 40 },
            ],
        };
        assert_eq!(
            lasso.crop_rect(100, 100),
            Some(PhysicalRect::new(10, 10, 21, 31))
        );
    }

    #[test]
    fn rect_math_does_not_overflow_at_extremes() {
        let r = PhysicalRect::new(i32::MAX - 1, 0, u32::MAX, 10);
        assert!(r.right() > i64::from(i32::MAX));
        assert!(r.intersection(&PhysicalRect::new(0, 0, 10, 10)).is_none());
    }
}
