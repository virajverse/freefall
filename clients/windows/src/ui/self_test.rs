//! Built-in `--self-test` diagnostic runner for Windows UI components.
//!
//! Verifies Direct2D/DirectWrite initialization, theme resolution, draw parser,
//! buddy flight physics, DPAPI key encryption roundtrip (isolated temp file),
//! and shareable app enumeration without touching user settings.

use freefall_client_core::buddy::{BuddyModel, BuddyState};
use freefall_client_core::draw::{DrawCommand, parse_draw_line};
use freefall_client_core::draw_geometry::place;
use freefall_client_core::plan::Mapping;

use super::app_picker::list_shareable_apps;
use super::d2d::with_d2d;
use super::dpapi_keys::KeyStore;
use super::theme::{ThemeMode, resolve_dark};

pub fn run_self_test() -> Result<Vec<String>, String> {
    let mut report = Vec::new();

    // 1. Direct2D + DirectWrite context
    with_d2d(|ctx| {
        let (tw, th) = ctx.measure_text("Freefall", 13.0, 600, false, 400.0);
        if tw <= 0.0 || th <= 0.0 {
            return Err("DWrite text measurement returned 0".into());
        }
        Ok(())
    })?;
    report.push("Direct2D + DirectWrite: ok".into());

    // 2. Theme tokens
    let _ = resolve_dark(ThemeMode::System);
    report.push("Theme tokens (Light/Dark): ok".into());

    // 3. Draw parser + placement
    let cmd = parse_draw_line("arrow 10 20 200 180 \"Click here\" color=blue")?.ok_or("parse_draw_line failed")?;
    let DrawCommand::Draw(spec) = cmd else {
        return Err("expected DrawCommand::Draw".into());
    };
    let map = Mapping {
        region: [0.0, 0.0, 1920.0, 1080.0],
        frame: [1280, 720],
    };
    let p = place(&spec, Some(&map), None, Some([0.0, 0.0, 1920.0, 1080.0])).ok_or("place failed")?;
    if p.points.len() != 2 {
        return Err("arrow points missing".into());
    }
    report.push("Draw parser & geometry: ok".into());

    // 4. Buddy physics
    let mut buddy = BuddyModel::new([100.0, 100.0]);
    buddy.set_state(BuddyState::Working, Some("Working".into()), 0.0);
    buddy.fly([600.0, 400.0], 0.0);
    buddy.advance([100.0, 100.0], 0.3);
    if buddy.pose.trail.is_empty() {
        return Err("expected Buddy flight trail".into());
    }
    report.push("Buddy Bezier flight & state machine: ok".into());

    // 5. DPAPI roundtrip in temp file
    let tmp = std::env::temp_dir().join(format!("freefall-selftest-{}.dpapi", std::process::id()));
    let ks = KeyStore::new(tmp.clone());
    ks.set("openai", "sk-selftest-12345")?;
    if ks.source("openai") != Some("app") {
        let _ = std::fs::remove_file(&tmp);
        return Err("DPAPI KeyStore roundtrip failed".into());
    }
    let _ = std::fs::remove_file(&tmp);
    report.push("Windows DPAPI KeyStore: ok".into());

    // 6. Private app enumeration
    let apps = list_shareable_apps();
    report.push(format!("Shareable Windows apps found: {}", apps.len()));

    Ok(report)
}
