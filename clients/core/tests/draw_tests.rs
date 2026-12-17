//! Unit tests for `draw.rs`, `draw_geometry.rs`, and `buddy.rs`.

use freefall_client_core::buddy::{BuddyModel, BuddySpeed, BuddyState, Flight, fit_notice};
use freefall_client_core::draw::{AnswerBlock, DrawBoard, DrawCommand, DrawItem, DrawShape, color_rgba, parse_draw_line};
use freefall_client_core::draw_geometry::{
    DrawPlacement, arrow_control, arrow_to_element, head_corners, place, place_card, polyline_point,
    smooth_segments,
};
use freefall_client_core::plan::Mapping;

#[test]
fn parses_all_draw_shapes_and_options() {
    let cases = [
        "box 10 20 100 50 \"Save\" color=orange",
        "box #3 \"Click\" @save keep",
        "circle 200 200 40 color=#ff6233",
        "ellipse 10 10 80 40",
        "line 0 0 100 100",
        "arrow 10 20 200 180 \"Here\" straight width=4",
        "stroke 10 10 20 30 40 25",
        "pen 10 10 5 5 10 -2 speed=fast",
        "marker 20 40 30 0 30 0 yellow",
        "step 2 #4 \"Next\"",
        "label 50 60 \"Tag\"",
        "card 100 100 \"Hello\\nWorld\" keep",
        "text 30 40 \"Look\"",
        "erase @save",
        "clear",
        "answer \"# Title\\n- First\\n1. Step\"",
    ];
    for line in cases {
        let parsed = parse_draw_line(line).unwrap_or_else(|e| panic!("{line}: {e}"));
        assert!(parsed.is_some(), "expected Some for {line}");
    }
    assert!(parse_draw_line("Click the Save button").unwrap().is_none());
    assert!(parse_draw_line("text 10 20 \"Enter your password\"").is_err());
    assert!(color_rgba(Some("blue")).is_some());
    assert!(color_rgba(Some("#11223344")).is_some());
}

#[test]
fn draw_board_evicts_oldest_non_kept_and_caps_kept() {
    let mut board = DrawBoard::new();
    for i in 0..24 {
        let mut spec = freefall_client_core::draw::DrawSpec::new(DrawShape::Box);
        spec.id = Some(format!("b{i}"));
        let item = DrawItem::new(format!("id{i}"), spec, DrawPlacement::new([0.0, 0.0, 10.0, 10.0], vec![], None), 0.0, 0.2);
        board.add(item).unwrap();
    }
    assert_eq!(board.items.len(), 24);
    let mut extra = freefall_client_core::draw::DrawSpec::new(DrawShape::Box);
    extra.id = Some("extra".into());
    board
        .add(DrawItem::new("extra".into(), extra, DrawPlacement::new([0.0, 0.0, 10.0, 10.0], vec![], None), 0.0, 0.2))
        .unwrap();
    assert_eq!(board.items.len(), 24);
    assert!(board.items.iter().all(|i| i.name() != Some("b0")));
}

#[test]
fn placement_and_catmull_rom_and_arrow_curve() {
    let map = Mapping {
        region: [0.0, 0.0, 1920.0, 1080.0],
        frame: [1280, 720],
    };
    let DrawCommand::Draw(spec) = parse_draw_line("arrow 100 100 300 200").unwrap().unwrap() else {
        panic!("expected draw");
    };
    let p = place(&spec, Some(&map), None, Some([0.0, 0.0, 1920.0, 1080.0])).unwrap();
    assert_eq!(p.points.len(), 2);
    let ctrl = arrow_control(p.points[0], p.points[1], false).unwrap();
    assert!(ctrl[1] < (p.points[0][1] + p.points[1][1]) / 2.0 + 1.0);
    let (l, r) = head_corners(p.points[1], 0.0, 14.0);
    assert!(l[0] < p.points[1][0] && r[0] < p.points[1][0]);

    let segs = smooth_segments(&[[0.0, 0.0], [10.0, 20.0], [30.0, 10.0]]);
    assert_eq!(segs.len(), 2);
    let mid = polyline_point(&[[0.0, 0.0], [100.0, 0.0]], 0.5).unwrap();
    assert!((mid[0] - 50.0).abs() < 1e-6);

    let (a, b) = arrow_to_element([500.0, 500.0, 80.0, 30.0], Some([0.0, 0.0, 1920.0, 1080.0]), 90.0);
    assert!(a[0] < b[0]);

    let card = place_card([260.0, 120.0], Some([1800.0, 100.0, 80.0, 30.0]), [0.0, 0.0], [0.0, 0.0, 1920.0, 1080.0], 16.0, 40.0);
    assert!(card[0] + card[2] <= 1920.0 - 16.0 + 1e-6);
}

#[test]
fn answer_blocks_and_buddy_flight() {
    let blocks = AnswerBlock::parse("# Heading\nHello\n- Bullet\n1. One\n```rust\nlet x = 1;\n```\n---");
    assert_eq!(blocks.len(), 6);
    assert_eq!(fit_notice("Could not locate the requested button in the active window", 40).chars().count() <= 41, true);

    let f = Flight::plan([100.0, 300.0], [500.0, 300.0], 1.0, BuddySpeed::Normal);
    assert!(f.control[1] < 300.0);
    assert!(f.finished(1.0 + f.duration + 0.01));
    assert!(!f.trail(1.0 + f.duration * 0.5).is_empty());

    let mut m = BuddyModel::new([100.0, 100.0]);
    m.request_confirm("c1".into(), "press return".into(), 10.0, 0.0);
    assert_eq!(m.state, BuddyState::Waiting);
    // Settling window (< 0.5s) blocks premature approval
    assert!(m.answer_confirm(true, None, None, 0.1).is_none());
    // After 0.6s approval succeeds
    let ans = m.answer_confirm(true, None, None, 0.6);
    assert_eq!(ans, Some(("c1".into(), true)));
}
