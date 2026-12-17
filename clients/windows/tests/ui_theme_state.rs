//! Unit tests for theme tokens, AppState / TaskBook / Settings, and DPAPI KeyStore.

use freefall_client_core::buddy::BuddyState;
use freefall_protocol::{Mode, TaskUpdated};
use freefall_windows::ui::dpapi_keys::{KEY_ENVS, KeyStore, default_base_url, validate_base_url};
use freefall_windows::ui::state::{Settings, Step, StepStatus, TaskBook, words_for_line};
use freefall_windows::ui::theme::{ThemeMode, palette, parse_draw_color, resolve_dark};
use freefall_windows::ui::tts_win::clean_tts_text;

#[test]
fn theme_tokens_match_macos_palette() {
    let light_canopy = palette::CANOPY.resolve(false);
    let dark_canopy = palette::CANOPY.resolve(true);
    assert!((light_canopy.r - 1.0).abs() < 0.01);
    assert!(dark_canopy.g > light_canopy.g);
    let _ = resolve_dark(ThemeMode::Light);
    assert!(!resolve_dark(ThemeMode::Light));
    assert!(resolve_dark(ThemeMode::Dark));
    assert_ne!(parse_draw_color(Some("red"), false), parse_draw_color(Some("blue"), false));
}

#[test]
fn task_book_and_settings_roundtrip() {
    let tmp = std::env::temp_dir().join(format!("ff-settings-{}.json", std::process::id()));
    let mut s = Settings::default();
    s.mode = Mode::Drive;
    s.drive_consent = true;
    s.private_app = "notepad".into();
    s.save(&tmp);
    let loaded = Settings::load(&tmp);
    assert_eq!(loaded.mode, Mode::Drive);
    assert!(loaded.drive_consent);
    assert_eq!(loaded.private_app, "notepad");
    assert_eq!(loaded.stt, "groq:whisper-large-v3-turbo");
    assert_eq!(loaded.tts_engine, "edge");
    assert_eq!(loaded.tts_voice, "en-US-ChristopherNeural");
    assert_eq!(loaded.tts_rate, "+0%");
    assert_eq!(loaded.tts_server_url, "http://127.0.0.1:5050");
    assert_eq!(loaded.brain_url, "ws://127.0.0.1:63749/v1/session");
    assert_eq!(clean_tts_text("## Title\n- **Bold** `code`\n```py\nprint(1)\n```\nDone."), "Title. Bold code. Done.");
    let _ = std::fs::remove_file(&tmp);

    let mut tasks = Vec::new();
    let tu = TaskUpdated {
        task_id: serde_json::json!(1),
        state: "active".into(),
        title: "Open notepad".into(),
        notes: vec![],
        origin: None,
    };
    TaskBook::update(&mut tasks, &tu, Some("s1"), Mode::DryRun, 100.0);
    assert_eq!(tasks.len(), 1);
    TaskBook::record_step(
        &mut tasks,
        Step {
            id: "c1".into(),
            line: "click 10 20".into(),
            text: words_for_line("click 10 20"),
            status: StepStatus::Done,
            ok: true,
            via: "dry-run".into(),
            see: Some(5.0),
            send: Some(1.0),
            think: Some(120.0),
            act: Some(4.0),
            app: None,
            check: None,
            waited_ms: None,
        },
        Some("s1"),
    );
    assert_eq!(tasks[0].steps[0].text, "Clicked");
    assert!((tasks[0].steps[0].total_ms() - 130.0).abs() < 0.01);
    assert_eq!(BuddyState::from_label("Waiting for you"), BuddyState::Waiting);
}

#[test]
fn dpapi_keystore_encrypts_and_removes() {
    let tmp = std::env::temp_dir().join(format!("ff-keys-{}.dpapi", std::process::id()));
    let ks = KeyStore::new(tmp.clone());
    ks.set("gemini", "AIzaTestKey123456").unwrap();
    assert_eq!(ks.source("gemini"), Some("app"));
    let raw = std::fs::read(&tmp).unwrap();
    assert!(!String::from_utf8_lossy(&raw).contains("AIzaTestKey123456"));
    ks.remove("gemini").unwrap();
    assert_ne!(ks.source("gemini"), Some("app"));

    // Custom OpenAI-compatible key + arbitrary custom env var key
    ks.set("openai-compatible", "sk-compat-xyz999").unwrap();
    ks.set("env:GROQ_API_KEY", "gsk_custom_abc123").unwrap();
    assert_eq!(ks.source("openai-compatible"), Some("app"));
    let envs = ks.env_vars();
    assert!(envs.iter().any(|(k, v)| k == "OPENAI_COMPATIBLE_API_KEY" && v == "sk-compat-xyz999"));
    assert!(envs.iter().any(|(k, v)| k == "GROQ_API_KEY" && v == "gsk_custom_abc123"));
    let _ = std::fs::remove_file(&tmp);

    // Base URL validation (https & localhost ok, cleartext remote refused)
    assert_eq!(validate_base_url("https://api.groq.com/openai/v1/").unwrap(), "https://api.groq.com/openai/v1");
    assert_eq!(validate_base_url("http://localhost:11434/v1").unwrap(), "http://localhost:11434/v1");
    assert!(validate_base_url("http://example.com/v1").is_err());
    assert!(validate_base_url("https://user:pass@example.com/v1").is_err());

    assert!(KEY_ENVS.iter().any(|(v, e, _)| *v == "groq" && *e == "GROQ_API_KEY"));
    assert_eq!(default_base_url("groq"), "https://api.groq.com/openai/v1");
}
