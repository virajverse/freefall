//! Unit tests for draw overlay hit-testing, label anchoring, hotkeys, and view state.

use std::collections::HashMap;

use freefall_client_core::buddy::BuddyState;
use freefall_client_core::draw::{DrawCommand, DrawItem, parse_draw_line};
use freefall_client_core::draw_geometry::DrawPlacement;
use freefall_windows::ui::draw_paint::{DrawHit, close_rect, hit_test, label_anchor};
use freefall_windows::ui::hotkeys::parse_hotkey;
use freefall_windows::ui::shortcut_recorder::ShortcutRecorder;
use freefall_windows::ui::view_state::{ConnectionStatus, MenuBarActivity, format_duration, status_badge};

#[test]
fn overlay_hit_test_hits_box_edge_but_passes_through_center() {
    let DrawCommand::Draw(spec) = parse_draw_line("box 100 100 200 150 \"Target\"").unwrap().unwrap() else {
        panic!("expected draw");
    };
    let item = DrawItem::new(
        "d1".into(),
        spec,
        DrawPlacement::new([100.0, 100.0, 200.0, 150.0], vec![], None),
        0.0,
        0.2,
    );
    let cards = HashMap::new();
    let measure = |s: &str, _sz: f32, _mw: f32| (s.len() as f32 * 7.0, 16.0);
    let bounds = |_: [f64; 2]| Some([0.0, 0.0, 1920.0, 1080.0]);

    // Inside center of box -> None (click-through to underlying app!)
    assert_eq!(hit_test([200.0, 175.0], std::slice::from_ref(&item), &cards, None, 1.0, bounds, measure), None);
    // On outline edge -> Shape
    assert_eq!(
        hit_test([100.0, 150.0], std::slice::from_ref(&item), &cards, None, 1.0, bounds, measure),
        Some(DrawHit::Shape("d1".into()))
    );
    // Hover close button -> Close
    let cr = close_rect(&item);
    assert_eq!(
        hit_test([cr[0] + 4.0, cr[1] + 4.0], std::slice::from_ref(&item), &cards, Some("d1"), 1.0, bounds, measure),
        Some(DrawHit::Close("d1".into()))
    );
    let anchor = label_anchor(&item, Some([0.0, 0.0, 1920.0, 1080.0]), measure);
    assert!(anchor[0] > 300.0);
}

#[test]
fn hotkeys_and_menu_bar_activity() {
    assert!(parse_hotkey("Ctrl+Shift+Space").is_some());
    assert!(parse_hotkey("Alt+F4").is_some());
    assert_eq!(ShortcutRecorder::key_from_vk(true, true, false, 0x20).as_deref(), Some("Ctrl+Shift+Space"));

    let act = MenuBarActivity {
        label: BuddyState::Listening,
        microphone_open: false,
    };
    assert_eq!(act.display_label(), BuddyState::Idle);
    let (txt, _) = status_badge(&ConnectionStatus::Connected, act, false);
    assert_eq!(txt, "Ready");
    assert_eq!(format_duration(125.0), "2 min");
}
