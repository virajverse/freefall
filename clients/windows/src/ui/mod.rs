//! Freefall Native Windows UI (`freefall-ui`):
//! Direct2D + DirectWrite + Layered Overlay + System Tray + Popover + Onboarding
//! + Settings + History + Share + DPAPI Keys + Real Windows Backends.

pub mod app_notes;
pub mod app_picker;
pub mod audio_win;
pub mod buddy_paint;
pub mod chatgpt_plan;
pub mod components;
pub mod consent;
pub mod d2d;
pub mod demo_stage;
pub mod dpapi_keys;
pub mod draw_paint;
pub mod history;
pub mod hotkeys;
pub mod onboarding;
pub mod onboarding_agent;
pub mod onboarding_art;
pub mod onboarding_style;
pub mod onboarding_voice;
pub mod overlay;
pub mod popover;
pub mod self_test;
pub mod session_bridge;
pub mod settings;
pub mod share;
pub mod shortcut_recorder;
pub mod speech_model;
pub mod state;
pub mod theme;
pub mod tray;
pub mod tts_win;
pub mod updater;
pub mod view_state;

use std::cell::RefCell;
use std::time::{Duration, Instant};

use freefall_client_core::buddy::BuddyState;
use freefall_client_core::draw::{DrawCommand, DrawItem, parse_draw_line};
use freefall_client_core::draw_geometry::{place, polyline_duration};
use freefall_protocol::{Mode, NackScope};
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData};
use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
use windows::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, CreateWindowExW, DefWindowProcW, DispatchMessageW, FindWindowExW,
    GetMessageW, GetWindowThreadProcessId, HWND_MESSAGE, KillTimer, MSG, PostMessageW,
    PostQuitMessage, RegisterClassW, SetTimer, TranslateMessage, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_APP, WM_DESTROY, WM_HOTKEY, WM_LBUTTONUP, WM_RBUTTONUP, WM_TIMER, WNDCLASSW,
};
use windows::core::w;

use self::audio_win::{MicRecorder, play_pcm};
use self::consent::{show_confirm_modal, show_drive_consent};
use self::demo_stage::show_demo_window;
use self::history::{HistoryCallbacks, open_history, refresh_history};
use self::hotkeys::{
    HOTKEY_OPEN_ID, HOTKEY_TALK_ID, is_hotkey_held, register_global, unregister_global,
};
use self::onboarding::{OnboardingCallbacks, open_onboarding, refresh_onboarding};
use self::overlay::OverlayManager;
use self::popover::{
    PopoverAction, PopoverHostEvent, PopoverSnapshot, clear_edit_text, create_popover,
    hide_popover, is_popover_visible, pick_next_private_app, show_popover, toggle_popover,
    toggle_popover_from_tray, update_popover,
};
use self::session_bridge::{BridgeConfig, BridgeHandle, BridgeToUi, UiToBridge, WM_BRIDGE_EVENT};
use self::settings::{SettingsCallbacks, SettingsTab, open_settings_at, refresh_settings};
use self::state::{AppState, CaptureScopeMode, new_uuid, set_active_theme_mode};
use self::tray::{TrayAction, TrayIcon, WM_TRAY};
use self::view_state::ConnectionStatus;

const WM_REOPEN: u32 = WM_APP + 102;
const TIMER_TALK_HOLD_ID: usize = 9001;

struct UiController {
    msg_hwnd: HWND,
    state: AppState,
    overlay: OverlayManager,
    tray: TrayIcon,
    bridge: BridgeHandle,
    mic: Option<MicRecorder>,
    last_spoken_task_run: Option<String>,
    talk_started_at: Option<Instant>,
}

thread_local! {
    static APP: RefCell<Option<UiController>> = const { RefCell::new(None) };
}

fn try_reopen_existing(kind: usize) -> bool {
    unsafe {
        let Ok(hwnd) = FindWindowExW(Some(HWND_MESSAGE), None, w!("FreefallMessageHost"), None) else {
            return false;
        };
        if hwnd.0.is_null() {
            return false;
        }
        let mut pid = 0u32;
        let _ = GetWindowThreadProcessId(hwnd, Some(&mut pid));
        if pid != 0 {
            let _ = AllowSetForegroundWindow(pid);
        }
        let _ = PostMessageW(Some(hwnd), WM_REOPEN, WPARAM(kind), LPARAM(0));
        true
    }
}

pub fn run_ui() -> i32 {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--self-test") {
        match self_test::run_self_test() {
            Ok(lines) => {
                for l in lines {
                    println!("{l}");
                }
                return 0;
            }
            Err(e) => {
                eprintln!("self-test failed: {e}");
                return 1;
            }
        }
    }

    if !args.iter().any(|a| a == "--allow-multi") {
        let kind: usize = if args.iter().any(|a| a == "--settings") {
            1
        } else if args.iter().any(|a| a == "--settings-keys") {
            2
        } else if args.iter().any(|a| a == "--settings-voice") {
            3
        } else if args.iter().any(|a| a == "--onboarding") {
            4
        } else if args.iter().any(|a| a == "--demo") {
            5
        } else {
            0
        };
        if try_reopen_existing(kind) {
            return 0;
        }
    }

    if let Err(e) = crate::win::init() {
        eprintln!("windows init failed: {e}");
        return 1;
    }

    unsafe {
        let class = w!("FreefallMessageHost");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(host_wndproc),
            lpszClassName: class,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let Ok(msg_hwnd) = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            w!("FreefallHost"),
            WINDOW_STYLE(0),
            0,
            0,
            0,
            0,
            Some(HWND_MESSAGE),
            None,
            None,
            None,
        ) else {
            return 1;
        };

        let state = AppState::load_default();
        set_active_theme_mode(state.settings.theme_mode());
        let overlay = OverlayManager::new();
        if let Err(e) = overlay.show() {
            eprintln!("overlay failed: {e}");
        }
        overlay.set_visible_to_capture(state.settings.let_model_see_freefall);
        {
            let mut ost = overlay.state.borrow_mut();
            ost.theme_mode = state.settings.theme_mode();
            ost.buddy.visible = state.settings.show_buddy;
            ost.buddy.follow_pointer = state.settings.follow_cursor;
            ost.buddy.speed = state.settings.buddy_speed();
        }

        let tray = match TrayIcon::install(msg_hwnd, BuddyState::Idle, "Freefall — Ready (Click to open)") {
            Ok(t) => t,
            Err(e) => {
                eprintln!("tray failed: {e}");
                return 1;
            }
        };
        let bridge = BridgeHandle::spawn(msg_hwnd);

        let _ = register_global(msg_hwnd, HOTKEY_OPEN_ID, &state.settings.open_hotkey);
        let _ = register_global(msg_hwnd, HOTKEY_TALK_ID, &state.settings.talk_hotkey);

        if let Err(e) = create_popover(|ev| handle_popover_event(ev)) {
            eprintln!("popover failed: {e}");
        }

        let open_demo = args.iter().any(|a| a == "--demo");
        let open_ob = args.iter().any(|a| a == "--onboarding") || !state.settings.onboarded;
        let open_set_voice = args.iter().any(|a| a == "--settings-voice");
        let open_set_keys = args.iter().any(|a| a == "--settings-keys");
        let open_set = args.iter().any(|a| a == "--settings");

        let cfg = make_bridge_config(&state);
        bridge.send(UiToBridge::Connect(cfg));

        let snap = PopoverSnapshot::from_state(&state);
        APP.with(|c| {
            *c.borrow_mut() = Some(UiController {
                msg_hwnd,
                state,
                overlay,
                tray,
                bridge,
                mic: None,
                last_spoken_task_run: None,
                talk_started_at: None,
            });
        });

        wire_overlay_callbacks();
        update_popover(snap);

        if open_demo {
            let _ = show_demo_window();
        } else if open_set_voice {
            trigger_settings_tab(Some(SettingsTab::VoiceShortcuts));
        } else if open_set_keys {
            trigger_settings_tab(Some(SettingsTab::BrainKeys));
        } else if open_set {
            trigger_settings();
        } else if open_ob {
            trigger_onboarding();
        } else {
            show_popover();
        }

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }

        tts_win::stop();
        APP.with(|c| {
            if let Some(ctrl) = c.borrow_mut().take() {
                unregister_global(ctrl.msg_hwnd, HOTKEY_OPEN_ID);
                unregister_global(ctrl.msg_hwnd, HOTKEY_TALK_ID);
                ctrl.bridge.send(UiToBridge::Shutdown);
                ctrl.overlay.hide();
            }
        });
    }
    0
}

fn wire_overlay_callbacks() {
    APP.with(|c| {
        let b = c.borrow();
        let Some(ref ctrl) = *b else {
            return;
        };
        let mut ost = ctrl.overlay.state.borrow_mut();
        ost.callbacks.on_stop = Some(Box::new(|| {
            stop_active_run();
        }));
        ost.callbacks.on_confirm = Some(Box::new(|cid, approved| {
            APP.with(|c| {
                if let Some(ref ctrl) = *c.borrow() {
                    ctrl.bridge.send(UiToBridge::ConfirmReply { confirm_id: cid, approved });
                }
            });
        }));
        ost.callbacks.on_copy_text = Some(Box::new(|txt| {
            copy_to_clipboard(&txt);
        }));
        ost.drawing.on_event = Some(Box::new(|ev| {
            APP.with(|c| {
                if let Some(ref ctrl) = *c.borrow() {
                    ctrl.bridge.send(UiToBridge::DrawFeedback(ev));
                }
            });
        }));
    });
}

fn make_bridge_config(st: &AppState) -> BridgeConfig {
    BridgeConfig {
        brain_url: st.settings.brain_url.clone(),
        mode: st.settings.mode,
        scope_mode: st.settings.capture_mode,
        private_app: st.settings.private_app.clone(),
        drive_consent: st.settings.drive_consent,
        confirm_risky: st.settings.confirm_risky,
        drawing_on: st.settings.drawing_on,
        draw_visible: st.settings.let_model_see_freefall,
        auto_start_brain: st.settings.auto_start_brain,
        provider: st.settings.provider.clone(),
        stt: st.settings.stt.clone(),
        stt_language: st.settings.stt_language.clone(),
        base_urls: st.settings.base_urls.clone(),
    }
}

fn sync_ui() {
    let data = APP.with(|c| {
        let b = c.borrow();
        let ctrl = (*b).as_ref()?;
        let theme_mode = ctrl.state.settings.theme_mode();
        let pop_snap = PopoverSnapshot::from_state(&ctrl.state);
        let tasks = ctrl.state.tasks.clone();
        let ob = (
            ctrl.state.settings.capture_mode,
            ctrl.state.settings.private_app.clone(),
            ctrl.state.settings.provider.clone(),
            ctrl.state.settings.voice_on,
            ctrl.state.settings.stt.clone(),
            ctrl.state.settings.tts_engine.clone(),
            ctrl.state.settings.tts_voice.clone(),
            ctrl.state.settings.tts_rate.clone(),
            ctrl.state.settings.tts_server_url.clone(),
            ctrl.state.settings.talk_hotkey.clone(),
            ctrl.state.settings.open_hotkey.clone(),
        );
        let act = ctrl.state.menu_activity();
        let disp = act.display_label();
        let tip = if disp == BuddyState::Idle {
            "Freefall — Ready (Click to open)".to_string()
        } else {
            format!("Freefall — {}", disp.word())
        };
        {
            let mut ost = ctrl.overlay.state.borrow_mut();
            ost.theme_mode = theme_mode;
            ost.buddy.visible = ctrl.state.settings.show_buddy;
            ost.buddy.follow_pointer = ctrl.state.settings.follow_cursor;
            ost.buddy.speed = ctrl.state.settings.buddy_speed();
        }
        ctrl.overlay.set_visible_to_capture(ctrl.state.settings.let_model_see_freefall);
        let settings_snap = ctrl.state.settings.clone();
        Some((theme_mode, pop_snap, tasks, ob, disp, tip, settings_snap))
    });
    let Some((theme_mode, pop_snap, tasks, ob, disp, tip, settings_snap)) = data else {
        return;
    };
    set_active_theme_mode(theme_mode);
    update_popover(pop_snap);
    refresh_history(tasks);
    refresh_settings(&settings_snap);
    refresh_onboarding(ob.0, ob.1, ob.2, ob.3, ob.4, ob.5, ob.6, ob.7, ob.8, ob.9, ob.10);
    APP.with(|c2| {
        if let Some(ref mut ctrl) = *c2.borrow_mut() {
            ctrl.tray.update(disp, &tip);
        }
    });
}

fn stop_active_run() {
    tts_win::stop();
    APP.with(|c| {
        if let Some(ref mut ctrl) = *c.borrow_mut() {
            ctrl.bridge.send(UiToBridge::Stop { scope: NackScope::Escape });
            let mut ost = ctrl.overlay.state.borrow_mut();
            let now = ost.now_s();
            ost.buddy.set_state(BuddyState::Paused, Some("Paused".into()), now);
            ost.drawing.clear(true);
        }
    });
    sync_ui();
}

fn toggle_mic() {
    APP.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ref mut ctrl) = *b else {
            return;
        };
        if let Some(mic) = ctrl.mic.take() {
            ctrl.talk_started_at = None;
            unsafe {
                let _ = KillTimer(Some(ctrl.msg_hwnd), TIMER_TALK_HOLD_ID);
            }
            let pcm = mic.stop();
            ctrl.state.listening = false;
            if !pcm.is_empty() {
                let mut ost = ctrl.overlay.state.borrow_mut();
                let now = ost.now_s();
                ost.buddy.set_state(BuddyState::Thinking, Some("Thinking…".into()), now);
                ctrl.bridge.send(UiToBridge::AudioPcm(pcm));
            }
        } else {
            tts_win::stop();
            match MicRecorder::start() {
                Ok(m) => {
                    ctrl.mic = Some(m);
                    ctrl.state.listening = true;
                    let mut ost = ctrl.overlay.state.borrow_mut();
                    let now = ost.now_s();
                    ost.buddy.set_state(BuddyState::Listening, Some("Listening".into()), now);
                }
                Err(e) => {
                    ctrl.state.answer = Some(e);
                    ctrl.state.answer_is_problem = true;
                }
            }
        }
    });
    sync_ui();
}

fn handle_popover_event(ev: PopoverHostEvent) {
    match ev {
        PopoverHostEvent::DraftChanged(txt) => {
            APP.with(|c| {
                if let Some(ref mut ctrl) = *c.borrow_mut() {
                    ctrl.state.draft = txt;
                }
            });
        }
        PopoverHostEvent::Action(act) => match act {
            PopoverAction::OpenSettings => {
                hide_popover(false);
                trigger_settings();
            }
            PopoverAction::HidePopover => hide_popover(false),
            PopoverAction::OpenHistory => {
                hide_popover(false);
                trigger_history();
            }
            PopoverAction::OpenOnboarding => {
                hide_popover(false);
                trigger_onboarding();
            }
            PopoverAction::ToggleMic => toggle_mic(),
            PopoverAction::SubmitAsk => {
                let text = APP.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(ref mut ctrl) = *b else {
                        return String::new();
                    };
                    let t = ctrl.state.draft.trim().to_string();
                    ctrl.state.draft.clear();
                    ctrl.state.answer = None;
                    if !t.is_empty() {
                        ctrl.bridge.send(UiToBridge::Ask { text: t.clone(), replay: false });
                    }
                    t
                });
                if !text.is_empty() {
                    clear_edit_text();
                    sync_ui();
                }
            }
            PopoverAction::ToggleLive => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        let next = !ctrl.state.live;
                        ctrl.state.live = next;
                        ctrl.bridge.send(UiToBridge::SetLive {
                            on: next,
                            provider: ctrl.state.settings.live_provider.clone(),
                            speak: ctrl.state.settings.voice_on,
                        });
                    }
                });
                sync_ui();
            }
            PopoverAction::SetMode(mode) => {
                let mut need_drive = false;
                let mut reconnect = false;
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        match ctrl.state.set_mode(mode) {
                            Ok(()) => reconnect = true,
                            Err(e) => {
                                if mode == Mode::Drive && !ctrl.state.settings.drive_consent {
                                    need_drive = true;
                                } else {
                                    ctrl.state.answer = Some(e);
                                    ctrl.state.answer_is_problem = true;
                                }
                            }
                        }
                    }
                });
                if need_drive {
                    prompt_drive_consent();
                } else if reconnect {
                    reconnect_bridge();
                }
                sync_ui();
            }
            PopoverAction::CyclePrivateApp => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        let next = pick_next_private_app(&ctrl.state.settings.private_app);
                        ctrl.state.settings.private_app = next;
                        ctrl.state.settings.capture_mode = CaptureScopeMode::App;
                        ctrl.state.save_settings();
                    }
                });
                reconnect_bridge();
                sync_ui();
            }
            PopoverAction::StopTask => stop_active_run(),
            PopoverAction::CopyAnswer => {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow()
                        && let Some(ref a) = ctrl.state.answer
                    {
                        copy_to_clipboard(a);
                    }
                });
            }
            PopoverAction::InsertAnswer => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut()
                        && let Some(ref a) = ctrl.state.answer
                    {
                        let cmd = format!("type \"{}\"", a.replace('"', "\\\""));
                        ctrl.bridge.send(UiToBridge::Ask { text: cmd, replay: false });
                    }
                });
            }
            PopoverAction::DismissAnswer => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.answer = None;
                    }
                });
                sync_ui();
            }
            PopoverAction::RetryConnect => reconnect_bridge(),
            PopoverAction::UseDemoModel => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.settings.provider = "fake:demo".into();
                        ctrl.state.save_settings();
                    }
                });
                reconnect_bridge();
                sync_ui();
            }
            PopoverAction::Quit => unsafe { PostQuitMessage(0) },
        },
    }
}

fn reconnect_bridge() {
    APP.with(|c| {
        if let Some(ref ctrl) = *c.borrow() {
            ctrl.bridge.send(UiToBridge::Connect(make_bridge_config(&ctrl.state)));
        }
    });
}

fn prompt_drive_consent() {
    show_drive_consent(|approved, _| {
        if approved {
            APP.with(|c| {
                if let Some(ref mut ctrl) = *c.borrow_mut() {
                    ctrl.state.settings.drive_consent = true;
                    ctrl.state.settings.mode = Mode::Drive;
                    ctrl.state.save_settings();
                }
            });
            reconnect_bridge();
            sync_ui();
        }
    });
}

fn trigger_settings() {
    trigger_settings_tab(None);
}

fn trigger_settings_tab(initial_tab: Option<SettingsTab>) {
    let cur = APP.with(|c| c.borrow().as_ref().map(|x| x.state.settings.clone()));
    let Some(s) = cur else {
        return;
    };
    open_settings_at(
        s,
        initial_tab,
        SettingsCallbacks {
            on_changed: Box::new(|new_settings| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        let old_open = ctrl.state.settings.open_hotkey.clone();
                        let old_talk = ctrl.state.settings.talk_hotkey.clone();
                        ctrl.state.settings = new_settings;
                        ctrl.state.save_settings();
                        if ctrl.state.settings.open_hotkey != old_open {
                            let _ = register_global(ctrl.msg_hwnd, HOTKEY_OPEN_ID, &ctrl.state.settings.open_hotkey);
                        }
                        if ctrl.state.settings.talk_hotkey != old_talk {
                            let _ = register_global(ctrl.msg_hwnd, HOTKEY_TALK_ID, &ctrl.state.settings.talk_hotkey);
                        }
                    }
                });
                reconnect_bridge();
                sync_ui();
            }),
            on_request_drive_consent: Box::new(|| prompt_drive_consent()),
        },
    );
}

fn trigger_history() {
    let tasks = APP.with(|c| c.borrow().as_ref().map(|x| x.state.tasks.clone()).unwrap_or_default());
    open_history(
        tasks,
        HistoryCallbacks {
            on_replay: Box::new(|title| {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        ctrl.bridge.send(UiToBridge::Ask { text: title, replay: true });
                    }
                });
            }),
            on_clear: Box::new(|| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.tasks.clear();
                        ctrl.state.save_history();
                    }
                });
                sync_ui();
            }),
            on_copy: Box::new(|txt| copy_to_clipboard(&txt)),
        },
    );
}

fn trigger_onboarding() {
    let snap = APP.with(|c| {
        c.borrow().as_ref().map(|x| {
            (
                x.state.settings.capture_mode,
                x.state.settings.private_app.clone(),
                x.state.settings.provider.clone(),
                x.state.settings.voice_on,
                x.state.settings.stt.clone(),
                x.state.settings.tts_engine.clone(),
                x.state.settings.tts_voice.clone(),
                x.state.settings.tts_rate.clone(),
                x.state.settings.tts_server_url.clone(),
                x.state.settings.talk_hotkey.clone(),
                x.state.settings.open_hotkey.clone(),
            )
        })
    });
    let Some((cm, pa, prov, von, stt, engine, voice, rate, s_url, thk, ohk)) = snap else {
        return;
    };
    open_onboarding(
        cm,
        pa,
        prov,
        von,
        stt,
        engine,
        voice,
        rate,
        s_url,
        thk,
        ohk,
        OnboardingCallbacks {
            on_select_scope: Box::new(|scope, app| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.settings.capture_mode = scope;
                        ctrl.state.settings.private_app = app;
                        ctrl.state.save_settings();
                    }
                });
                reconnect_bridge();
                sync_ui();
            }),
            on_select_provider: Box::new(|p| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.settings.provider = p;
                        ctrl.state.save_settings();
                    }
                });
                reconnect_bridge();
                sync_ui();
            }),
            on_toggle_voice: Box::new(|| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.settings.voice_on = !ctrl.state.settings.voice_on;
                        ctrl.state.save_settings();
                    }
                });
                sync_ui();
            }),
            on_open_key_settings: Box::new(|| trigger_settings_tab(Some(SettingsTab::BrainKeys))),
            on_open_voice_settings: Box::new(|| trigger_settings_tab(Some(SettingsTab::VoiceShortcuts))),
            on_finish: Box::new(|| {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.settings.onboarded = true;
                        ctrl.state.save_settings();
                    }
                });
                show_popover();
                sync_ui();
            }),
        },
    );
}

fn process_bridge_events() {
    let events = APP.with(|c| {
        c.borrow()
            .as_ref()
            .map(|ctrl| ctrl.bridge.drain())
            .unwrap_or_default()
    });
    if events.is_empty() {
        return;
    }
    for ev in events {
        match ev {
            BridgeToUi::Status { status, detail } => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.status = match status.as_str() {
                            "connecting" => ConnectionStatus::Connecting,
                            "connected" => ConnectionStatus::Connected,
                            "unreachable" => ConnectionStatus::Unreachable(detail.clone()),
                            _ => ConnectionStatus::Off,
                        };
                        if !detail.is_empty() {
                            ctrl.state.brain_note = Some(detail);
                        } else if status == "connected" {
                            ctrl.state.brain_note = None;
                        }
                    }
                });
            }
            BridgeToUi::SessionCreated { session, provider } => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.brain_session = Some(session);
                        ctrl.state.brain_provider = provider;
                    }
                });
            }
            BridgeToUi::Label { label, detail } => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.label = BuddyState::from_label(&label);
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.set_label(&label, detail.as_deref(), now);
                    }
                });
            }
            BridgeToUi::Say(text) => {
                let mut speak_cfg: Option<(String, String, String, String)> = None;
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.last_spoken_task_run = ctrl
                            .state
                            .active_task()
                            .and_then(|t| t.run.clone());
                        ctrl.state.answer = Some(text.clone());
                        ctrl.state.answer_is_problem = false;
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.say(&text, now);
                        if ctrl.state.settings.voice_on && !ctrl.state.live {
                            speak_cfg = Some((
                                ctrl.state.settings.tts_engine.clone(),
                                ctrl.state.settings.tts_voice.clone(),
                                ctrl.state.settings.tts_rate.clone(),
                                ctrl.state.settings.tts_server_url.clone(),
                            ));
                        }
                    }
                });
                if let Some((engine, voice, rate, url)) = speak_cfg {
                    tts_win::speak(&text, &engine, &voice, &rate, &url);
                }
            }
            BridgeToUi::TaskUpdated(t) => {
                let mut speak_summary: Option<(String, String, String, String, String)> = None;
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.on_task_updated(&t);
                        if t.state == "done" {
                            let tid = match &t.task_id {
                                serde_json::Value::String(s) => s.clone(),
                                other => other.to_string(),
                            };
                            let run_key = state::TaskBook::run_key(ctrl.state.brain_session.as_deref(), &tid);
                            let already_spoke = ctrl.last_spoken_task_run.as_deref() == Some(run_key.as_str());
                            if already_spoke {
                                ctrl.last_spoken_task_run = None;
                            } else if let Some(summary) = t.notes.last().map(|s| s.trim()).filter(|s| {
                                !s.is_empty() && !matches!(*s, "done" | "asked" | "stopped")
                            }) {
                                let text = summary.to_string();
                                ctrl.state.answer = Some(text.clone());
                                ctrl.state.answer_is_problem = false;
                                let mut ost = ctrl.overlay.state.borrow_mut();
                                let now = ost.now_s();
                                ost.buddy.say(&text, now);
                                if ctrl.state.settings.voice_on && !ctrl.state.live {
                                    speak_summary = Some((
                                        text,
                                        ctrl.state.settings.tts_engine.clone(),
                                        ctrl.state.settings.tts_voice.clone(),
                                        ctrl.state.settings.tts_rate.clone(),
                                        ctrl.state.settings.tts_server_url.clone(),
                                    ));
                                }
                            }
                        }
                    }
                });
                if let Some((text, engine, voice, rate, url)) = speak_summary {
                    tts_win::speak(&text, &engine, &voice, &rate, &url);
                }
            }
            BridgeToUi::CommandDone { cmd_id, line, ok, via } => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.on_command_done(&cmd_id, &line, ok, &via);
                    }
                });
            }
            BridgeToUi::ClockReport(cr) => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.on_clock_report(&cr);
                    }
                });
            }
            BridgeToUi::ConfirmRequest { confirm_id, summary, countdown_s, .. } => {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.request_confirm(confirm_id.clone(), summary.clone(), countdown_s, now);
                    }
                });
                let cid = confirm_id.clone();
                show_confirm_modal(confirm_id, summary, countdown_s, move |approved, stop_all| {
                    APP.with(|c| {
                        if let Some(ref ctrl) = *c.borrow() {
                            ctrl.bridge.send(UiToBridge::ConfirmReply {
                                confirm_id: cid.clone(),
                                approved,
                            });
                            if stop_all {
                                ctrl.bridge.send(UiToBridge::Stop { scope: NackScope::Escape });
                            }
                            let mut ost = ctrl.overlay.state.borrow_mut();
                            let now = ost.now_s();
                            ost.buddy.answer_confirm(approved, None, None, now);
                        }
                    });
                    sync_ui();
                });
            }
            BridgeToUi::SafetyStarted(ev) => {
                if let Some(t) = ev.target {
                    APP.with(|c| {
                        if let Some(ref ctrl) = *c.borrow() {
                            let mut ost = ctrl.overlay.state.borrow_mut();
                            let now = ost.now_s();
                            ost.buddy.preview([t.x, t.y], now);
                        }
                    });
                }
            }
            BridgeToUi::SafetyFinished(ev) => {
                if ev.withdrawn == Some(true) {
                    APP.with(|c| {
                        if let Some(ref ctrl) = *c.borrow() {
                            let mut ost = ctrl.overlay.state.borrow_mut();
                            let now = ost.now_s();
                            ost.buddy.cancel_preview(None, now);
                        }
                    });
                }
            }
            BridgeToUi::DrawLine { line, mapping, element_rect } => {
                let mut speak_answer: Option<(String, String, String, String, String)> = None;
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut()
                        && let Ok(Some(cmd)) = parse_draw_line(&line)
                    {
                        let mut answer_plain: Option<String> = None;
                        {
                            let mut ost = ctrl.overlay.state.borrow_mut();
                            let now = ost.now_s();
                            match cmd {
                                DrawCommand::Clear => ost.drawing.clear(false),
                                DrawCommand::Draw(spec) => {
                                    if spec.shape == freefall_client_core::draw::DrawShape::Erase {
                                        if let Some(ref id) = spec.id {
                                            ost.drawing.erase_name(id);
                                        } else if let Some(p) = place(&spec, mapping.as_ref(), element_rect, None) {
                                            ost.drawing.erase_touching(p.rect);
                                        }
                                        return;
                                    }
                                    if spec.shape == freefall_client_core::draw::DrawShape::Answer
                                        && let Some(ref raw) = spec.text
                                    {
                                        let plain = freefall_client_core::draw::AnswerBlock::plain(raw).trim().to_string();
                                        if !plain.is_empty() {
                                            answer_plain = Some(plain);
                                        }
                                    }
                                    let bounds = ost.panels.first().map(|p| p.bounds);
                                    let placed = place(&spec, mapping.as_ref(), element_rect, bounds).unwrap_or_else(|| {
                                        let b = bounds.unwrap_or([0.0, 0.0, 1280.0, 800.0]);
                                        freefall_client_core::draw_geometry::DrawPlacement::new(
                                            [b[0] + b[2] - 400.0, b[1] + 60.0, 380.0, 120.0],
                                            vec![],
                                            Some([b[0] + b[2] - 400.0, b[1] + 60.0]),
                                        )
                                    });
                                    let draw_t = if spec.shape.paced() {
                                        polyline_duration(&placed.points, spec.speed.unwrap_or(700) as f64)
                                    } else {
                                        0.45
                                    };
                                    if spec.shape.is_ink() {
                                        ost.buddy.trace(placed.points.clone(), draw_t, now);
                                    }
                                    let mut item = DrawItem::new(new_uuid(), spec, placed, now, draw_t);
                                    item.on_element = element_rect.is_some();
                                    let _ = ost.drawing.add(item, now);
                                }
                            }
                        }
                        if let Some(plain) = answer_plain {
                            ctrl.last_spoken_task_run = ctrl.state.active_task().and_then(|t| t.run.clone());
                            ctrl.state.answer = Some(plain.clone());
                            ctrl.state.answer_is_problem = false;
                            if ctrl.state.settings.voice_on && !ctrl.state.live {
                                speak_answer = Some((
                                    plain,
                                    ctrl.state.settings.tts_engine.clone(),
                                    ctrl.state.settings.tts_voice.clone(),
                                    ctrl.state.settings.tts_rate.clone(),
                                    ctrl.state.settings.tts_server_url.clone(),
                                ));
                            }
                        }
                    }
                });
                if let Some((text, engine, voice, rate, url)) = speak_answer {
                    tts_win::speak(&text, &engine, &voice, &rate, &url);
                }
            }
            BridgeToUi::PointAt { x, y, label, mapping } => {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        let gx_gy = if let Some(m) = mapping {
                            m.to_global(x as i64, y as i64).unwrap_or((x, y))
                        } else {
                            (x, y)
                        };
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.point([gx_gy.0, gx_gy.1], 6.0, now);
                        if !label.is_empty() {
                            ost.buddy.say(&label, now);
                        }
                    }
                });
            }
            BridgeToUi::LiveState(ls) => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.live = ls.on;
                        ctrl.state.live_detail = ls.error;
                    }
                });
            }
            BridgeToUi::LiveTranscript(lt) => {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.transcript(&lt.text, now);
                    }
                });
            }
            BridgeToUi::LiveActivity(_) => {}
            BridgeToUi::VoiceAudio(pcm) => {
                let speak = APP.with(|c| c.borrow().as_ref().is_some_and(|x| x.state.settings.voice_on));
                if speak {
                    std::thread::spawn(move || play_pcm(&pcm));
                }
            }
            BridgeToUi::UserEscapeOnce => {
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        ost.drawing.clear(true);
                        ost.buddy.clear_trace();
                    }
                });
            }
            BridgeToUi::UserEscapeTwice => {
                tts_win::stop();
                APP.with(|c| {
                    if let Some(ref ctrl) = *c.borrow() {
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.set_state(BuddyState::Paused, Some("Paused".into()), now);
                        ost.drawing.clear(true);
                    }
                });
            }
            BridgeToUi::BrainNote(n) => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.brain_note = Some(n);
                    }
                });
            }
            BridgeToUi::Error(e) => {
                APP.with(|c| {
                    if let Some(ref mut ctrl) = *c.borrow_mut() {
                        ctrl.state.answer = Some(e.clone());
                        ctrl.state.answer_is_problem = true;
                        let mut ost = ctrl.overlay.state.borrow_mut();
                        let now = ost.now_s();
                        ost.buddy.show_error(&e, now);
                    }
                });
            }
        }
    }
    sync_ui();
}

pub fn copy_to_clipboard(text: &str) {
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    unsafe {
        if OpenClipboard(None).is_ok() {
            let _ = EmptyClipboard();
            let bytes = wide.len() * 2;
            if let Ok(hmem) = GlobalAlloc(GMEM_MOVEABLE, bytes) {
                let ptr = GlobalLock(hmem);
                if !ptr.is_null() {
                    std::ptr::copy_nonoverlapping(wide.as_ptr(), ptr as *mut u16, wide.len());
                    let _ = GlobalUnlock(hmem);
                    let _ = SetClipboardData(13, Some(windows::Win32::Foundation::HANDLE(hmem.0))); // CF_UNICODETEXT = 13
                }
            }
            let _ = CloseClipboard();
        }
    }
}

extern "system" fn host_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_BRIDGE_EVENT => {
            process_bridge_events();
            LRESULT(0)
        }
        WM_HOTKEY => {
            match wparam.0 as i32 {
                HOTKEY_OPEN_ID => toggle_popover(),
                HOTKEY_TALK_ID => {
                    toggle_mic();
                    let arm_timer = APP.with(|c| {
                        let mut b = c.borrow_mut();
                        let Some(ref mut ctrl) = *b else {
                            return None;
                        };
                        if ctrl.mic.is_some() {
                            ctrl.talk_started_at = Some(Instant::now());
                            Some(ctrl.msg_hwnd)
                        } else {
                            ctrl.talk_started_at = None;
                            None
                        }
                    });
                    if let Some(mh) = arm_timer {
                        unsafe {
                            let _ = SetTimer(Some(mh), TIMER_TALK_HOLD_ID, 35, None);
                        }
                    }
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_TIMER => {
            if wparam.0 == TIMER_TALK_HOLD_ID {
                let (kill_only, stop_and_send) = APP.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(ref mut ctrl) = *b else {
                        return (true, false);
                    };
                    if ctrl.mic.is_none() {
                        ctrl.talk_started_at = None;
                        return (true, false);
                    }
                    if is_hotkey_held(&ctrl.state.settings.talk_hotkey) {
                        return (false, false);
                    }
                    let held = ctrl.talk_started_at.is_some_and(|t| t.elapsed() >= Duration::from_millis(280));
                    ctrl.talk_started_at = None;
                    (true, held)
                });
                if kill_only {
                    unsafe {
                        let _ = KillTimer(Some(hwnd), TIMER_TALK_HOLD_ID);
                    }
                }
                if stop_and_send {
                    toggle_mic();
                }
            }
            LRESULT(0)
        }
        WM_REOPEN => {
            match wparam.0 {
                1 => trigger_settings(),
                2 => trigger_settings_tab(Some(SettingsTab::BrainKeys)),
                3 => trigger_settings_tab(Some(SettingsTab::VoiceShortcuts)),
                4 => trigger_onboarding(),
                5 => {
                    let _ = show_demo_window();
                }
                _ => {
                    let need_ob = APP.with(|c| c.borrow().as_ref().is_some_and(|x| !x.state.settings.onboarded));
                    if need_ob {
                        trigger_onboarding();
                    } else {
                        show_popover();
                    }
                }
            }
            LRESULT(0)
        }
        WM_TRAY => {
            let ev = (lparam.0 & 0xFFFF) as u32;
            if ev == WM_LBUTTONUP {
                toggle_popover_from_tray();
            } else if ev == WM_RBUTTONUP {
                let pop_vis = is_popover_visible();
                let menu_info = APP.with(|c| {
                    c.borrow().as_ref().map(|ctrl| (ctrl.tray.hwnd(), ctrl.state.label.busy()))
                });
                let act = menu_info.and_then(|(thwnd, busy)| TrayIcon::show_menu_for_hwnd(thwnd, busy, pop_vis));
                if let Some(a) = act {
                    match a {
                        TrayAction::TogglePopover => toggle_popover(),
                        TrayAction::StopActive => stop_active_run(),
                        TrayAction::ClearDrawings => APP.with(|c| {
                            if let Some(ref ctrl) = *c.borrow() {
                                ctrl.overlay.state.borrow_mut().drawing.clear(true);
                            }
                        }),
                        TrayAction::OpenHistory => trigger_history(),
                        TrayAction::OpenSettings => trigger_settings(),
                        TrayAction::OpenOnboarding => trigger_onboarding(),
                        TrayAction::OpenDemo => {
                            let _ = show_demo_window();
                        }
                        TrayAction::Quit => unsafe { PostQuitMessage(0) },
                    }
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            unsafe { PostQuitMessage(0) };
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
