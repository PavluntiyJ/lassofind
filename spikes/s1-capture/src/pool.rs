//! Overlay window pool: one pre-created, hidden, undecorated, topmost window
//! per monitor, reconciled against the live `DisplayLayout`.
//!
//! `PoolPlan::plan` is pure (unit-tested against synthetic layouts);
//! `OverlayPool::apply` performs the plan with Tauri.

use std::collections::BTreeMap;
use std::time::Instant;

use tauri::window::Color;
use tauri::{AppHandle, Manager, PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindow};
use vs_core::geometry::{DisplayLayout, MonitorId, MonitorInfo, PhysicalRect};

use crate::frames::monitor_key;

#[derive(Debug, Clone, PartialEq)]
pub struct PoolEntry {
    pub label: String,
    pub monitor: MonitorInfo,
}

#[derive(Debug, Clone, PartialEq)]
pub enum PoolOp {
    Create { label: String, monitor: MonitorInfo },
    /// Same monitor id, new bounds/scale/primary: move + resize in place.
    Move { label: String, monitor: MonitorInfo },
    Destroy { label: String, id: MonitorId },
}

/// Pool state independent of Tauri (so it can be tested).
#[derive(Debug, Default, Clone)]
pub struct PoolPlan {
    pub entries: BTreeMap<MonitorId, PoolEntry>,
    /// Bumped for every created window so a label is never reused while the
    /// previous window with that name may still be closing.
    generation: u32,
}

impl PoolPlan {
    pub fn layout(&self) -> DisplayLayout {
        DisplayLayout {
            monitors: self.entries.values().map(|e| e.monitor.clone()).collect(),
        }
    }

    /// Computes the operations that turn the pool into `next` and updates
    /// the bookkeeping. An empty `next` is ignored: Windows briefly reports
    /// zero monitors during mode switches, sleep/resume and RDP hand-over,
    /// and tearing down every webview then would cost ~100 ms+ per monitor
    /// on the next press.
    pub fn plan(&mut self, next: &DisplayLayout) -> Vec<PoolOp> {
        if next.monitors.is_empty() {
            return Vec::new();
        }
        let diff = self.layout().diff(next);
        let mut ops = Vec::new();
        for id in diff.removed {
            if let Some(e) = self.entries.remove(&id) {
                ops.push(PoolOp::Destroy { label: e.label, id });
            }
        }
        for m in diff.changed {
            if let Some(e) = self.entries.get_mut(&m.id) {
                e.monitor = m.clone();
                ops.push(PoolOp::Move {
                    label: e.label.clone(),
                    monitor: m,
                });
            }
        }
        for m in diff.added {
            self.generation += 1;
            let label = format!("ovl-{}-{}", monitor_key(&m.id.0), self.generation);
            self.entries.insert(
                m.id.clone(),
                PoolEntry {
                    label: label.clone(),
                    monitor: m.clone(),
                },
            );
            ops.push(PoolOp::Create { label, monitor: m });
        }
        ops
    }

    /// Forget a window (e.g. it failed verification) so the next plan
    /// recreates it.
    pub fn forget(&mut self, id: &MonitorId) -> Option<PoolEntry> {
        self.entries.remove(id)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum ShowMode {
    /// Deliver frame, wait until the hidden page decoded it, then show.
    ReadyThenShow,
    /// Like ReadyThenShow but also waits for a double requestAnimationFrame
    /// in the hidden page (a rendered frame) before showing.
    RafThenShow,
    /// Show immediately (page shows black), then deliver the frame.
    ShowThenLoad,
    /// Window is permanently shown but DWM-cloaked; uncloak when ready.
    Cloak,
    /// Cloak, but uncloak only after the page produced a frame (double rAF).
    CloakPainted,
}

impl ShowMode {
    pub const ALL: [Self; 5] = [
        Self::ReadyThenShow,
        Self::RafThenShow,
        Self::ShowThenLoad,
        Self::Cloak,
        Self::CloakPainted,
    ];

    pub fn cloaked(self) -> bool {
        matches!(self, Self::Cloak | Self::CloakPainted)
    }
    pub fn name(self) -> &'static str {
        match self {
            Self::ReadyThenShow => "ready-then-show",
            Self::RafThenShow => "raf-then-show",
            Self::ShowThenLoad => "show-then-load",
            Self::Cloak => "cloak",
            Self::CloakPainted => "cloak-painted",
        }
    }
    pub fn parse(s: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == s)
    }
}

#[derive(Debug, Default, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ApplyReport {
    pub created: Vec<String>,
    pub moved: Vec<String>,
    pub destroyed: Vec<String>,
    pub create_ms: Vec<f64>,
    pub mismatches: Vec<String>,
}

pub struct OverlayPool {
    pub plan: PoolPlan,
    pub mode: ShowMode,
    /// Transparent window + page cleared to transparent on hide: a stale
    /// first frame after show then reveals the live desktop (≈ the frozen
    /// frame) instead of black.
    pub transparent: bool,
}

impl OverlayPool {
    pub fn new(mode: ShowMode) -> Self {
        Self {
            plan: PoolPlan::default(),
            mode,
            transparent: false,
        }
    }

    pub fn with_transparency(mut self, transparent: bool) -> Self {
        self.transparent = transparent;
        self
    }

    pub fn windows(&self, app: &AppHandle) -> Vec<(PoolEntry, WebviewWindow)> {
        self.plan
            .entries
            .values()
            .filter_map(|e| Some((e.clone(), app.get_webview_window(&e.label)?)))
            .collect()
    }

    /// Plans and applies; then verifies every window rect and recreates
    /// windows whose geometry could not be applied (WM_DPICHANGED can resize
    /// a window that moved to a monitor with another scale).
    pub fn reconcile(&mut self, app: &AppHandle, next: &DisplayLayout) -> ApplyReport {
        let mut report = ApplyReport::default();
        let ops = self.plan.plan(next);
        self.apply(app, ops, &mut report);
        let bad: Vec<MonitorId> = self
            .windows(app)
            .into_iter()
            .filter(|(e, w)| !rect_matches(w, &e.monitor.bounds))
            .map(|(e, _)| e.monitor.id)
            .collect();
        for id in bad {
            if let Some(e) = self.plan.forget(&id) {
                report.mismatches.push(e.label.clone());
                if let Some(w) = app.get_webview_window(&e.label) {
                    let _ = w.destroy();
                }
            }
        }
        if !report.mismatches.is_empty() {
            let ops = self.plan.plan(next);
            self.apply(app, ops, &mut report);
        }
        report
    }

    fn apply(&mut self, app: &AppHandle, ops: Vec<PoolOp>, report: &mut ApplyReport) {
        for op in ops {
            match op {
                PoolOp::Destroy { label, .. } => {
                    if let Some(w) = app.get_webview_window(&label) {
                        let _ = w.destroy();
                    }
                    report.destroyed.push(label);
                }
                PoolOp::Move { label, monitor } => {
                    if let Some(w) = app.get_webview_window(&label) {
                        place(&w, &monitor.bounds);
                    }
                    report.moved.push(label);
                }
                PoolOp::Create { label, monitor } => {
                    let t = Instant::now();
                    match create_overlay(app, &label, &monitor.bounds, self.mode, self.transparent) {
                        Ok(_) => {
                            report.create_ms.push(t.elapsed().as_secs_f64() * 1000.0);
                            report.created.push(label);
                        }
                        Err(e) => {
                            eprintln!("create {label}: {e}");
                            self.plan.forget(&monitor.id);
                        }
                    }
                }
            }
        }
    }
}

/// Position first, then size: moving onto a monitor with a different scale
/// triggers WM_DPICHANGED, which tao answers by resizing the window to the
/// suggested rect; the explicit size afterwards wins.
pub fn place(w: &WebviewWindow, r: &PhysicalRect) {
    let _ = w.set_position(PhysicalPosition::new(r.x, r.y));
    let _ = w.set_size(PhysicalSize::new(r.width, r.height));
}

pub fn rect_matches(w: &WebviewWindow, r: &PhysicalRect) -> bool {
    let (Ok(p), Ok(s)) = (w.outer_position(), w.outer_size()) else {
        return false;
    };
    p.x == r.x && p.y == r.y && s.width == r.width && s.height == r.height
}

pub fn create_overlay(
    app: &AppHandle,
    label: &str,
    bounds: &PhysicalRect,
    mode: ShowMode,
    transparent: bool,
) -> tauri::Result<WebviewWindow> {
    let w = tauri::WebviewWindowBuilder::new(app, label, WebviewUrl::App("overlay.html".into()))
        .title("Visual Search overlay")
        .decorations(false)
        .resizable(false)
        .maximizable(false)
        .minimizable(false)
        .shadow(false)
        .skip_taskbar(true)
        .always_on_top(true)
        .focused(false)
        .visible(false)
        .disable_drag_drop_handler()
        // Never white: black (opaque) or fully transparent until painted.
        .transparent(transparent)
        .background_color(if transparent {
            Color(0, 0, 0, 0)
        } else {
            Color(0, 0, 0, 255)
        })
        .build()?;
    place(&w, bounds);
    if mode.cloaked()
        && let Some(h) = crate::win32::hwnd_of(&w)
    {
        let _ = crate::win32::set_cloak(h, true);
        crate::win32::show_no_activate(h);
    }
    Ok(w)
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

    fn layout(ms: &[MonitorInfo]) -> DisplayLayout {
        DisplayLayout {
            monitors: ms.to_vec(),
        }
    }

    fn this_machine() -> DisplayLayout {
        layout(&[
            mon(r"\\.\DISPLAY2", 0, 0, 2560, 1440, 1.0),
            mon(r"\\.\DISPLAY1", 2560, 0, 2560, 1440, 1.0),
        ])
    }

    #[test]
    fn first_plan_creates_one_window_per_monitor() {
        let mut p = PoolPlan::default();
        let ops = p.plan(&this_machine());
        assert_eq!(ops.len(), 2);
        assert!(ops.iter().all(|o| matches!(o, PoolOp::Create { .. })));
        let labels: Vec<_> = p.entries.values().map(|e| e.label.as_str()).collect();
        assert!(labels.contains(&"ovl-DISPLAY1-2") || labels.contains(&"ovl-DISPLAY1-1"));
        assert!(p.plan(&this_machine()).is_empty(), "stable layout → no ops");
    }

    #[test]
    fn unplug_and_replug_gets_a_fresh_label() {
        let mut p = PoolPlan::default();
        p.plan(&this_machine());
        let old = p.entries[&MonitorId(r"\\.\DISPLAY1".into())].label.clone();
        let only_primary = layout(&[mon(r"\\.\DISPLAY2", 0, 0, 2560, 1440, 1.0)]);
        assert_eq!(
            p.plan(&only_primary),
            vec![PoolOp::Destroy {
                label: old.clone(),
                id: MonitorId(r"\\.\DISPLAY1".into())
            }]
        );
        let ops = p.plan(&this_machine());
        let PoolOp::Create { label, .. } = &ops[0] else {
            panic!("expected create, got {ops:?}")
        };
        assert_ne!(label, &old, "label must not be reused");
    }

    #[test]
    fn scale_change_moves_in_place() {
        let mut p = PoolPlan::default();
        p.plan(&this_machine());
        // 150 % on DISPLAY1: physical bounds unchanged, scale changes.
        let scaled = layout(&[
            mon(r"\\.\DISPLAY2", 0, 0, 2560, 1440, 1.0),
            mon(r"\\.\DISPLAY1", 2560, 0, 2560, 1440, 1.5),
        ]);
        let ops = p.plan(&scaled);
        assert_eq!(ops.len(), 1);
        assert!(matches!(&ops[0], PoolOp::Move { monitor, .. } if monitor.scale_factor == 1.5));
    }

    #[test]
    fn rearrange_to_negative_origin() {
        let mut p = PoolPlan::default();
        p.plan(&this_machine());
        // User drags DISPLAY1 to the left of the primary.
        let left = layout(&[
            mon(r"\\.\DISPLAY2", 0, 0, 2560, 1440, 1.0),
            mon(r"\\.\DISPLAY1", -2560, -200, 2560, 1440, 1.0),
        ]);
        let ops = p.plan(&left);
        assert_eq!(ops.len(), 1);
        let PoolOp::Move { monitor, .. } = &ops[0] else {
            panic!("{ops:?}")
        };
        assert_eq!(monitor.bounds, PhysicalRect::new(-2560, -200, 2560, 1440));
        assert_eq!(
            p.layout().virtual_bounds(),
            Some(PhysicalRect::new(-2560, -200, 5120, 1640))
        );
    }

    #[test]
    fn resolution_change_and_primary_swap() {
        let mut p = PoolPlan::default();
        p.plan(&this_machine());
        let swapped = layout(&[
            MonitorInfo {
                is_primary: false,
                ..mon(r"\\.\DISPLAY2", -1920, 0, 1920, 1080, 1.0)
            },
            mon(r"\\.\DISPLAY1", 0, 0, 2560, 1440, 1.0),
        ]);
        let ops = p.plan(&swapped);
        assert_eq!(ops.len(), 2);
        assert!(ops.iter().all(|o| matches!(o, PoolOp::Move { .. })));
    }

    #[test]
    fn transient_empty_layout_keeps_the_pool() {
        let mut p = PoolPlan::default();
        p.plan(&this_machine());
        assert!(p.plan(&DisplayLayout::default()).is_empty());
        assert_eq!(p.entries.len(), 2);
    }

    #[test]
    fn monitor_renamed_is_destroy_plus_create() {
        // e.g. the same panel re-enumerated as DISPLAY3 after a driver reset.
        let mut p = PoolPlan::default();
        p.plan(&this_machine());
        let renamed = layout(&[
            mon(r"\\.\DISPLAY2", 0, 0, 2560, 1440, 1.0),
            mon(r"\\.\DISPLAY3", 2560, 0, 2560, 1440, 1.0),
        ]);
        let ops = p.plan(&renamed);
        assert_eq!(ops.len(), 2);
        assert!(matches!(ops[0], PoolOp::Destroy { .. }));
        assert!(matches!(ops[1], PoolOp::Create { .. }));
    }

    #[test]
    fn forget_forces_recreate() {
        let mut p = PoolPlan::default();
        p.plan(&this_machine());
        p.forget(&MonitorId(r"\\.\DISPLAY1".into()));
        let ops = p.plan(&this_machine());
        assert!(matches!(&ops[..], [PoolOp::Create { .. }]));
    }
}
