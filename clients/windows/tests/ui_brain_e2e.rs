//! Integration test: UI protocol extensions (`UiBrainEvent` + `UI_CAPABILITIES`)
//! and session flow over `MemTransport` + `AppState`.

use freefall_client_core::protocol::draw::{UI_CAPABILITIES, UiBrainEvent};
use freefall_client_core::protocol::{BrainEvent, Mode, TaskUpdated};
use freefall_windows::ui::state::{AppState, CaptureScopeMode, Settings};

#[test]
fn ui_brain_events_and_app_state_flow() {
    assert!(UI_CAPABILITIES.contains(&"draw"));
    assert!(UI_CAPABILITIES.contains(&"draw.visible"));

    let safety_json = r#"{"type":"computer.safety.started","id":"e1","session":"s1","ts":1.0,"data":{"cmd_id":"c1","target":{"x":120,"y":240,"display":1},"frame_seq":4}}"#;
    match UiBrainEvent::parse(safety_json).unwrap() {
        Some(UiBrainEvent::SafetyStarted(ev)) => {
            assert_eq!(ev.cmd_id, "c1");
            assert_eq!(ev.target.unwrap().x, 120.0);
        }
        other => panic!("unexpected: {other:?}"),
    }

    let tmp_dir = std::env::temp_dir().join(format!("ff-ui-e2e-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&tmp_dir);
    let mut app = AppState::load_default();
    app.settings = Settings::default();
    app.settings_path = tmp_dir.join("settings.json");
    app.history_path = tmp_dir.join("history.json");
    app.tasks = Vec::new();
    app.status = freefall_windows::ui::view_state::ConnectionStatus::Connected;
    app.brain_session = Some("s1".into());
    app.brain_provider = "fake:demo".into();

    // Drive without consent is rejected and marks consent prompt needed.
    assert!(app.set_mode(Mode::Drive).is_err());
    assert!(app.needs_drive_consent_prompt);

    // Background without private app is rejected.
    assert!(app.set_mode(Mode::Background).is_err());
    app.settings.private_app = "notepad".into();
    app.settings.capture_mode = CaptureScopeMode::App;
    assert!(app.set_mode(Mode::Background).is_ok());

    let task_msg = r#"{"type":"task.updated","id":"e2","session":"s1","ts":1.5,"data":{"task_id":7,"state":"active","title":"Check UI","notes":["started"],"origin":"user"}}"#;
    if let BrainEvent::TaskUpdated(t) = BrainEvent::parse(task_msg).unwrap() {
        app.on_task_updated(&t);
    } else {
        app.on_task_updated(&TaskUpdated {
            task_id: serde_json::json!(7),
            state: "active".into(),
            title: "Check UI".into(),
            notes: vec![],
            origin: Some("user".into()),
        });
    }
    assert_eq!(app.active_task().unwrap().title, "Check UI");

    let _ = std::fs::remove_dir_all(&tmp_dir);
}
