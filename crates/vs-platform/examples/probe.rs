//! Headless capture probe (spike S1). Opens no windows: it enumerates the
//! monitors, captures every one into memory N times and prints timings.
//!
//!     cargo run --release -p vs-platform --example probe -- [runs]

use std::time::Instant;

use vs_core::platform::ScreenCapturer;
use vs_platform::capture::XcapCapturer;

fn stats(mut v: Vec<f64>) -> String {
    v.sort_by(f64::total_cmp);
    let pct = |p: f64| v[((v.len() - 1) as f64 * p).round() as usize];
    format!(
        "min {:6.1}  median {:6.1}  p95 {:6.1}  max {:6.1} ms  (n={})",
        v[0],
        pct(0.5),
        pct(0.95),
        v[v.len() - 1],
        v.len()
    )
}

fn ms(t: Instant) -> f64 {
    t.elapsed().as_secs_f64() * 1000.0
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let runs: usize = std::env::args()
        .nth(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(30)
        .max(1);
    let session = vs_platform::session::detect();
    let cap = XcapCapturer::new(session);
    println!("session: {session:?}, backend: {:?}", cap.capabilities());

    let t = Instant::now();
    let layout = cap.layout()?;
    println!("layout: {:.2} ms", ms(t));
    for m in &layout.monitors {
        println!(
            "  {:<14} {:<16} x={:>6} y={:>6} {}x{} scale={} primary={}",
            m.id.0,
            m.name,
            m.bounds.x,
            m.bounds.y,
            m.bounds.width,
            m.bounds.height,
            m.scale_factor,
            m.is_primary
        );
    }
    println!("virtual bounds: {:?}", layout.virtual_bounds());

    // Warm-up, then timed full captures of all monitors.
    let frames = cap.capture_all()?;
    for f in &frames {
        let (w, h) = f.image.dimensions();
        let ok = w == f.monitor.bounds.width && h == f.monitor.bounds.height;
        println!(
            "  frame {:<14} {w}x{h} matches bounds: {ok}",
            f.monitor.id.0
        );
    }
    let mut all = Vec::with_capacity(runs);
    for _ in 0..runs {
        let t = Instant::now();
        let frames = cap.capture_all()?;
        all.push(ms(t));
        drop(frames);
    }
    println!("capture_all: {}", stats(all));
    Ok(())
}
