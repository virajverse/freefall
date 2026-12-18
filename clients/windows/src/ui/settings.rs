//! Tabbed Settings window:
//! General | Modes & Safety | Brain & Keys | Privacy | Drawings & Buddy | Voice & Shortcuts | Notes & Updates
//!
//! 1:1 port of `app/Sources/FreefallApp/SettingsView.swift`, with Windows DPAPI
//! encryption, custom OpenAI-compatible provider/base URL/model & custom key UI.

use std::cell::RefCell;
#[cfg(windows)]
use std::os::windows::process::CommandExt;
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, EndPaint, FONT_CHARSET, FONT_CLIP_PRECISION,
    FONT_OUTPUT_PRECISION, FONT_QUALITY, HBRUSH, HDC, HFONT, InvalidateRect, PAINTSTRUCT, SetBkColor, SetTextColor,
};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, ES_AUTOHSCROLL, ES_PASSWORD, GetClientRect, GetWindowTextW, HMENU, MB_DEFBUTTON2,
    MB_ICONINFORMATION, MB_YESNO, MessageBoxW, PostMessageW, PostQuitMessage, RegisterClassW, SW_HIDE, SW_SHOW,
    SWP_NOACTIVATE, SWP_NOZORDER, SendMessageW, SetForegroundWindow, SetWindowDisplayAffinity, SetWindowPos,
    SetWindowTextW, ShowWindow, WINDOW_DISPLAY_AFFINITY, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CTLCOLOREDIT,
    WM_DESTROY, WM_KEYDOWN, WM_LBUTTONDOWN, WM_MOUSEMOVE, WM_MOUSEWHEEL, WM_PAINT, WM_SETFONT, WM_SIZE, WNDCLASSW,
    WS_CAPTION, WS_CHILD, WS_CLIPCHILDREN, WS_OVERLAPPED, WS_SYSMENU, WS_TABSTOP, WS_VISIBLE,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::app_notes::{AppNotesStore, NotesAction};
use super::app_picker::list_shareable_apps;
use super::chatgpt_plan::probe_agent_clis;
use super::components::{
    HitList, paint_canopy_switch, paint_close_icon, paint_pill_chip, paint_play_icon, paint_primary_button,
    paint_secondary_button, paint_segmented_track,
};
use super::d2d::{
    AlignH, AlignV, Canvas, LayeredSurface, apply_window_icon, rgba_to_colorref, set_edit_cue_banner,
    style_window_frame, window_outer_size, with_d2d, work_area,
};
use super::dpapi_keys::{
    CUSTOM_ENV_PREFIX, KEY_ENVS, KeyStore, default_base_url, is_valid_env_name, validate_base_url, vendor_env_name,
};
use super::session_bridge::find_python_for_brain;
use super::shortcut_recorder::ShortcutRecorder;
use super::speech_model::{SpeechModelStatus, run_speech_model_action, speech_model_status};
use super::state::{
    CaptureScopeMode, DEFAULT_PROVIDER_SPEC, DEFAULT_STT_SPEC, DEFAULT_TTS_SERVER_URL, DEFAULT_TTS_VOICE, Settings,
    set_active_theme_mode, split_provider_spec,
};
use super::theme::{Rgba, TypeStyle, palette, radius, resolve_dark};
use super::tts_win::{TtsStatus, install_edge_tts, system_voices, test_speak, tts_status};
use super::updater::{UpdateStatus, VerifiedUpdate, check_for_updates, download_update, install_update};

const MODEL_INPUT_ID: usize = 6001;
const URL_INPUT_ID: usize = 6002;
const BRAIN_INPUT_ID: usize = 6003;
const KEY_INPUT_ID: usize = 6004;
const CUSTOM_ENV_INPUT_ID: usize = 6005;
const NOTE_APP_INPUT_ID: usize = 6006;
const NOTE_TEXT_INPUT_ID: usize = 6007;
const STT_INPUT_ID: usize = 6008;
const VOICE_INPUT_ID: usize = 6009;
const TTS_URL_INPUT_ID: usize = 6010;

const WM_TTS_ASYNC_DONE: u32 = WM_APP + 241;
const WM_VOICE_STATUS_DONE: u32 = WM_APP + 242;
const WM_MODELS_DONE: u32 = WM_APP + 243;
const WM_UPDATE_DONE: u32 = WM_APP + 244;
const WM_NOTES_DONE: u32 = WM_APP + 245;
static PENDING_TTS_NOTE: Mutex<Option<String>> = Mutex::new(None);
static PENDING_VOICE_STATUS: Mutex<Option<(TtsStatus, SpeechModelStatus, Vec<(String, String)>)>> = Mutex::new(None);
static PENDING_MODELS: Mutex<Option<(bool, DiscoveredCatalog)>> = Mutex::new(None);
static PENDING_UPDATE: Mutex<Option<Result<VerifiedUpdate, String>>> = Mutex::new(None);
static NEXT_NOTES_REQUEST: AtomicUsize = AtomicUsize::new(1);
static PENDING_NOTES: Mutex<Vec<(usize, NotesAction, Result<AppNotesStore, String>)>> = Mutex::new(Vec::new());

fn start_notes_request(hwnd: HWND, action: NotesAction) -> usize {
    let id = NEXT_NOTES_REQUEST.fetch_add(1, Ordering::Relaxed);
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let result = find_python_for_brain()
            .ok_or_else(|| "The Freefall brain was not found; set it up before editing notes.".to_string())
            .and_then(|python| super::app_notes::run(&python, &action));
        if let Ok(mut pending) = PENDING_NOTES.lock() {
            pending.push((id, action, result));
        }
        let posted = unsafe { PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_NOTES_DONE, WPARAM(id), LPARAM(0)) };
        if posted.is_err() && let Ok(mut pending) = PENDING_NOTES.lock() {
            pending.retain(|(request, _, _)| *request != id);
        }
    });
    id
}

fn refresh_notes(hwnd: HWND) {
    SET.with(|cell| {
        if let Some(ref mut st) = *cell.borrow_mut() && st.notes_request == 0 {
            st.notes_msg = "Loading notes…".into();
            st.notes_request = start_notes_request(hwnd, NotesAction::List);
        }
    });
}

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, serde::Deserialize)]
struct DiscoveredModel {
    spec: String,
    id: String,
    label: String,
    role: String,
    work: String,
    free: bool,
    price_tag: String,
    #[serde(default)]
    context: u64,
}

#[allow(dead_code)]
#[derive(Debug, Clone, serde::Deserialize, Default)]
struct DiscoveredCatalog {
    ok: bool,
    vendor: String,
    #[serde(default)]
    error: String,
    #[serde(default)]
    note: String,
    #[serde(default)]
    has_free_filter: bool,
    #[serde(default)]
    total_count: usize,
    #[serde(default)]
    models: Vec<DiscoveredModel>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ModelRoleFilter {
    All,
    Brain,
    Stt,
    Live,
}

fn fetch_models_async(hwnd: HWND, vendor: String, base_url: String, free_only: bool, auto_open: bool) {
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let Some(py) = find_python_for_brain() else {
            let cat = DiscoveredCatalog {
                ok: false,
                vendor: vendor.clone(),
                error: "Python .venv not found.".into(),
                note: "Run Freefall brain setup first to discover live models.".into(),
                ..Default::default()
            };
            if let Ok(mut g) = PENDING_MODELS.lock() {
                *g = Some((auto_open, cat));
            }
            if hwnd_raw != 0 {
                unsafe {
                    let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_MODELS_DONE, WPARAM(0), LPARAM(0));
                }
            }
            return;
        };
        let mut cmd = Command::new(&py);
        cmd.args(["-B", "-m", "freefall.model_discovery", "--vendor", &vendor, "--json"])
            .env("PYTHONUTF8", "1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        if !base_url.trim().is_empty() {
            cmd.args(["--base-url", base_url.trim()]);
        }
        if !free_only {
            cmd.arg("--all");
        }
        for (k, v) in KeyStore::default_store().env_vars() {
            cmd.env(k, v);
        }
        #[cfg(windows)]
        cmd.creation_flags(CREATE_NO_WINDOW);

        let cat = match cmd.output() {
            Ok(out) => {
                let text = String::from_utf8_lossy(&out.stdout);
                serde_json::from_str::<DiscoveredCatalog>(text.trim()).unwrap_or_else(|e| DiscoveredCatalog {
                    ok: false,
                    vendor: vendor.clone(),
                    error: format!("Invalid discovery output: {e}"),
                    note: "Could not parse live model list.".into(),
                    ..Default::default()
                })
            }
            Err(e) => DiscoveredCatalog {
                ok: false,
                vendor: vendor.clone(),
                error: format!("Model fetch failed: {e}"),
                note: format!("Could not query {vendor} models."),
                ..Default::default()
            },
        };
        if let Ok(mut g) = PENDING_MODELS.lock() {
            *g = Some((auto_open, cat));
        }
        if hwnd_raw != 0 {
            unsafe {
                let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_MODELS_DONE, WPARAM(0), LPARAM(0));
            }
        }
    });
}

fn post_tts_note(hwnd_raw: isize, msg: String) {
    if let Ok(mut g) = PENDING_TTS_NOTE.lock() {
        *g = Some(msg);
    }
    if hwnd_raw != 0 {
        unsafe {
            let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_TTS_ASYNC_DONE, WPARAM(0), LPARAM(0));
        }
    }
}

fn refresh_voice_statuses_async(hwnd: HWND) {
    let hwnd_raw = hwnd.0 as isize;
    std::thread::spawn(move || {
        let ts = tts_status();
        let py = find_python_for_brain();
        let ss = speech_model_status(py.as_deref());
        let voices = system_voices();
        if let Ok(mut g) = PENDING_VOICE_STATUS.lock() {
            *g = Some((ts, ss, voices));
        }
        if hwnd_raw != 0 {
            unsafe {
                let _ = PostMessageW(
                    Some(HWND(hwnd_raw as *mut _)),
                    WM_VOICE_STATUS_DONE,
                    WPARAM(0),
                    LPARAM(0),
                );
            }
        }
    });
}

const CUSTOM_VENDOR_ID: &str = "__custom__";
const EM_SETPASSWORDCHAR: u32 = 0x00CC;
const EM_SETCUEBANNER: u32 = 0x1501;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SettingsTab {
    General,
    Safety,
    BrainKeys,
    Privacy,
    Drawings,
    VoiceShortcuts,
    NotesUpdates,
    About,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum SetHit {
    Tab(SettingsTab),
    ToggleAutoStart,
    ToggleLaunchAtLogin,
    CycleMicrophone,
    CyclePointerTolerance,
    SetActionPace(String),
    CycleTheme,
    ToggleConfirmRisky,
    CycleCountdown,
    ToggleDriveConsent,
    SelectVendor(String),
    ToggleShowKey,
    SaveKey,
    RemoveKey,
    SelectPreset(String),
    ToggleModelDropdown,
    CloseModelDropdown,
    DropdownBg,
    RefreshModels,
    ToggleFreeOnly,
    SetModelRoleFilter(ModelRoleFilter),
    PickDiscoveredModel(String, String, String),
    ApplyModelSpec,
    SaveBaseUrl,
    ResetBaseUrl,
    ApplyBrainUrl,
    SetCaptureScreen,
    SetCapturePrivate,
    CyclePrivateApp,
    ToggleShowBuddy,
    ToggleFollowCursor,
    ToggleDrawingOn,
    ToggleDrawingsVisible,
    ToggleSeeFreefall,
    SetBuddySpeed(String),
    ToggleVoiceOn,
    SelectSttPreset(String),
    ApplySttSpec,
    SelectSttLang(String),
    ToggleSttLangDropdown,
    CloseSttLangDropdown,
    OpenSttKey(String),
    SelectTtsEngine(String),
    SelectTtsVoice(String),
    PreviousSystemVoicePage,
    NextSystemVoicePage,
    ApplyVoiceSpec,
    SetTtsRate(String),
    ApplyTtsServerUrl,
    TestTtsVoice,
    SetupTts,
    ToggleMemory,
    ClearMemory,
    RecordOpenHotkey,
    RecordTalkHotkey,
    ResetHotkeys,
    RecordStopHotkey,
    InstallSpeechModel(String),
    AddAppNote,
    RemoveAppNote(String),
    NotesPagePrevious,
    NotesPageNext,
    CheckUpdates,
    OpenReleases,
    RefreshClis,
    UseChatGptPlan,
    RunOnboarding,
}

pub struct SettingsCallbacks {
    pub on_changed: Box<dyn FnMut(Settings)>,
    pub on_request_drive_consent: Box<dyn FnMut()>,
    pub on_clear_memory: Box<dyn FnMut() -> Result<(), String>>,
    pub on_run_onboarding: Box<dyn FnMut()>,
}

struct SettingsUi {
    hwnd: HWND,
    model_edit: HWND,
    url_edit: HWND,
    brain_edit: HWND,
    key_edit: HWND,
    custom_env_edit: HWND,
    note_app_edit: HWND,
    note_text_edit: HWND,
    stt_edit: HWND,
    voice_edit: HWND,
    tts_url_edit: HWND,
    edit_font: HFONT,
    brush_light: HBRUSH,
    brush_dark: HBRUSH,
    tab: SettingsTab,
    settings: Settings,
    selected_vendor: String,
    show_key: bool,
    key_note: String,
    brain_note: String,
    speech_note: String,
    login_note: String,
    memory_note: String,
    notes_msg: String,
    recorder: ShortcutRecorder,
    tts_status: TtsStatus,
    system_voices: Vec<(String, String)>,
    system_voice_page: usize,
    speech_status: SpeechModelStatus,
    update_status: UpdateStatus,
    cli_summary: Vec<String>,
    notes_store: AppNotesStore,
    notes_request: usize,
    notes_page: usize,
    notes_loaded: bool,
    catalog: Option<DiscoveredCatalog>,
    dropdown_open: bool,
    stt_language_dropdown_open: bool,
    model_loading: bool,
    model_free_only: bool,
    model_role_filter: ModelRoleFilter,
    dropdown_scroll: usize,
    hovered: Option<SetHit>,
    hits: HitList<SetHit>,
    cb: Option<SettingsCallbacks>,
}

enum UpdateAction {
    Download {
        python: Option<PathBuf>,
        current: String,
        version: String,
    },
    Install(VerifiedUpdate),
}

thread_local! {
    static SET: RefCell<Option<SettingsUi>> = const { RefCell::new(None) };
}

pub fn open_settings(settings: Settings, cb: SettingsCallbacks) {
    open_settings_at(settings, None, cb);
}

pub fn refresh_settings(settings: &Settings) {
    let hwnd_opt = SET.with(|c| {
        if let Some(ref mut st) = *c.borrow_mut() {
            st.settings = settings.clone();
            Some(st.hwnd)
        } else {
            None
        }
    });
    if let Some(hwnd) = hwnd_opt {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

pub fn open_settings_at(settings: Settings, initial_tab: Option<SettingsTab>, cb: SettingsCallbacks) {
    let mut cb_opt = Some(cb);
    let existing = SET.with(|c| {
        if let Some(ref mut st) = *c.borrow_mut() {
            st.settings = settings.clone();
            st.cb = cb_opt.take();
            if let Some(t) = initial_tab {
                st.tab = t;
            }
            populate_brain_fields(st);
            populate_voice_fields(st);
            let want_voice = st.tab == SettingsTab::VoiceShortcuts;
            let want_models = st.tab == SettingsTab::BrainKeys;
            let want_notes = st.tab == SettingsTab::NotesUpdates;
            let m_vendor = url_vendor_for_ui(&st.settings.provider, &st.selected_vendor);
            let m_url = read_edit_string(st.url_edit);
            let m_free = st.model_free_only;
            let dark = resolve_dark(st.settings.theme_mode());
            Some((st.hwnd, dark, want_voice, want_models, want_notes, m_vendor, m_url, m_free))
        } else {
            None
        }
    });
    if let Some((hwnd, dark, want_voice, want_models, want_notes, m_vendor, m_url, m_free)) = existing {
        SET.with(|c| {
            if let Some(ref st) = *c.borrow() {
                sync_child_controls(st);
            }
        });
        style_window_frame(hwnd, dark);
        unsafe {
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
        if want_voice {
            refresh_voice_statuses_async(hwnd);
        }
        if want_models {
            fetch_models_async(hwnd, m_vendor, m_url, m_free, false);
        }
        if want_notes { refresh_notes(hwnd); }
        apply_pending_update();
        return;
    }
    SET.with(|c| unsafe {
        let class = w!("FreefallSettings");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(settings_wndproc),
            lpszClassName: class,
            ..Default::default()
        };
        let _ = RegisterClassW(&wc);
        let style = WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU | WS_VISIBLE | WS_CLIPCHILDREN;
        let ex = WINDOW_EX_STYLE(0);
        let wa = work_area();
        let cw = 820.min((wa.right - wa.left - 32).max(740));
        let ch = 684.min((wa.bottom - wa.top - 48).max(590));
        let (w, h) = window_outer_size(cw, ch, style, ex);
        let px = wa.left + ((wa.right - wa.left) - w).max(0) / 2;
        let py = wa.top + ((wa.bottom - wa.top) - h).max(0) / 2;
        if let Ok(hwnd) = CreateWindowExW(
            ex,
            class,
            w!("Freefall Settings"),
            style,
            px,
            py,
            w,
            h,
            None,
            None,
            None,
            None,
        ) {
            let dark = resolve_dark(settings.theme_mode());
            style_window_frame(hwnd, dark);
            apply_window_icon(hwnd);
            let _ = SetWindowDisplayAffinity(hwnd, WINDOW_DISPLAY_AFFINITY(0x0000_0011));

            let edit_font = CreateFontW(
                -13,
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                FONT_CHARSET(0),
                FONT_OUTPUT_PRECISION(0),
                FONT_CLIP_PRECISION(0),
                FONT_QUALITY(0),
                0,
                w!("Segoe UI"),
            );

            let mk_edit = |id: usize, extra: u32, cue: &str| -> HWND {
                let eh = CreateWindowExW(
                    WINDOW_EX_STYLE(0),
                    w!("EDIT"),
                    w!(""),
                    WS_CHILD | WS_TABSTOP | WINDOW_STYLE(ES_AUTOHSCROLL as u32 | extra),
                    0,
                    0,
                    100,
                    22,
                    Some(hwnd),
                    Some(HMENU(id as isize as *mut _)),
                    None,
                    None,
                )
                .unwrap_or_default();
                SendMessageW(eh, WM_SETFONT, Some(WPARAM(edit_font.0 as usize)), Some(LPARAM(1)));
                set_edit_cue_banner(eh, cue);
                let _ = ShowWindow(eh, SW_HIDE);
                eh
            };

            let model_edit = mk_edit(MODEL_INPUT_ID, 0, "vendor:model (e.g. openai-compatible:gpt-4o)");
            let url_edit = mk_edit(URL_INPUT_ID, 0, "Custom https://.../v1 or http://localhost:.../v1");
            let brain_edit = mk_edit(BRAIN_INPUT_ID, 0, super::state::DEFAULT_UI_BRAIN_URL);
            let key_edit = mk_edit(KEY_INPUT_ID, ES_PASSWORD as u32, "Paste secret API key…");
            let custom_env_edit = mk_edit(CUSTOM_ENV_INPUT_ID, 0, "Env var (e.g. GROQ_API_KEY)");
            let note_app_edit = mk_edit(NOTE_APP_INPUT_ID, 0, "App exe (e.g. notepad)");
            let note_text_edit = mk_edit(NOTE_TEXT_INPUT_ID, 0, "Instruction for this app…");
            let stt_edit = mk_edit(STT_INPUT_ID, 0, "groq:whisper-large-v3-turbo");
            let voice_edit = mk_edit(VOICE_INPUT_ID, 0, "en-US-ChristopherNeural");
            let tts_url_edit = mk_edit(TTS_URL_INPUT_ID, 0, "http://127.0.0.1:5050");

            let brush_light = CreateSolidBrush(rgba_to_colorref(palette::SURFACE_SUNKEN.resolve(false)));
            let brush_dark = CreateSolidBrush(rgba_to_colorref(palette::SURFACE_SUNKEN.resolve(true)));

            let init_vendor = vendor_for_provider(&settings.provider);
            let ui = SettingsUi {
                hwnd,
                model_edit,
                url_edit,
                brain_edit,
                key_edit,
                custom_env_edit,
                note_app_edit,
                note_text_edit,
                stt_edit,
                voice_edit,
                tts_url_edit,
                edit_font,
                brush_light,
                brush_dark,
                tab: initial_tab.unwrap_or(SettingsTab::General),
                settings,
                selected_vendor: init_vendor,
                show_key: false,
                key_note: String::new(),
                brain_note: String::new(),
                speech_note: String::new(),
                login_note: String::new(),
                memory_note: String::new(),
                notes_msg: String::new(),
                recorder: ShortcutRecorder::default(),
                tts_status: TtsStatus::default(),
                system_voices: Vec::new(),
                system_voice_page: 0,
                speech_status: SpeechModelStatus::default(),
                update_status: UpdateStatus::default(),
                cli_summary: Vec::new(),
                notes_store: AppNotesStore::default(),
                notes_request: 0,
                notes_page: 0,
                notes_loaded: false,
                catalog: None,
                dropdown_open: false,
                stt_language_dropdown_open: false,
                model_loading: false,
                model_free_only: true,
                model_role_filter: ModelRoleFilter::All,
                dropdown_scroll: 0,
                hovered: None,
                hits: HitList::default(),
                cb: cb_opt.take(),
            };
            populate_brain_fields(&ui);
            populate_voice_fields(&ui);
            let want_voice_refresh = ui.tab == SettingsTab::VoiceShortcuts;
            let want_models_refresh = ui.tab == SettingsTab::BrainKeys;
            let want_notes_refresh = ui.tab == SettingsTab::NotesUpdates;
            let m_vendor = url_vendor_for_ui(&ui.settings.provider, &ui.selected_vendor);
            let m_url = read_edit_string(ui.url_edit);
            sync_child_controls(&ui);
            *c.borrow_mut() = Some(ui);
            let _ = ShowWindow(hwnd, SW_SHOW);
            let _ = SetForegroundWindow(hwnd);
            if want_voice_refresh {
                refresh_voice_statuses_async(hwnd);
            }
            if want_models_refresh {
                fetch_models_async(hwnd, m_vendor, m_url, true, false);
            }
            if want_notes_refresh { refresh_notes(hwnd); }
        }
    });
    apply_pending_update();
}

fn apply_pending_update() {
    let result = PENDING_UPDATE.lock().ok().and_then(|mut pending| pending.take());
    let Some(result) = result else {
        return;
    };
    let hwnd = SET.with(|c| {
        let mut borrow = c.borrow_mut();
        let Some(ref mut st) = *borrow else {
            return None;
        };
        st.update_status.downloading = false;
        match result {
            Ok(update) => {
                st.update_status.note = format!(
                    "Freefall {} is downloaded and hash-verified. Click Install to verify its Windows signature and install.",
                    update.version
                );
                st.update_status.verified = Some(update);
            }
            Err(e) => {
                st.update_status.note = format!("Update download failed: {e}");
                st.update_status.verified = None;
            }
        }
        Some(st.hwnd)
    });
    if let Some(hwnd) = hwnd {
        unsafe {
            let _ = InvalidateRect(Some(hwnd), None, false);
        }
    }
}

fn confirm_update(hwnd: HWND, prompt: &str) -> bool {
    let mut wide: Vec<u16> = prompt.encode_utf16().collect();
    wide.push(0);
    unsafe {
        MessageBoxW(
            Some(hwnd),
            PCWSTR(wide.as_ptr()),
            w!("Freefall Update"),
            MB_YESNO | MB_ICONINFORMATION | MB_DEFBUTTON2,
        )
        .0 == 6 // IDYES
    }
}

fn run_update_action(hwnd: HWND, action: UpdateAction) {
    match action {
        UpdateAction::Download {
            python,
            current,
            version,
        } => {
            if !confirm_update(
                hwnd,
                &format!(
                    "Download Freefall {version} from the signed release feed? The installer will be checked before it can run."
                ),
            ) {
                return;
            }
            SET.with(|c| {
                if let Some(ref mut st) = *c.borrow_mut() {
                    st.update_status.downloading = true;
                    st.update_status.note = format!("Downloading and verifying Freefall {version}…");
                }
            });
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            let hwnd_raw = hwnd.0 as isize;
            std::thread::spawn(move || {
                let result = download_update(python.as_deref(), &current, &version);
                if let Ok(mut pending) = PENDING_UPDATE.lock() {
                    *pending = Some(result);
                }
                if hwnd_raw != 0 {
                    unsafe {
                        let _ = PostMessageW(Some(HWND(hwnd_raw as *mut _)), WM_UPDATE_DONE, WPARAM(0), LPARAM(0));
                    }
                }
            });
        }
        UpdateAction::Install(update) => {
            if !confirm_update(
                hwnd,
                &format!(
                    "Install the verified Freefall {} MSI? Freefall will close and Windows may ask for administrator approval.",
                    update.version
                ),
            ) {
                return;
            }
            match install_update(&update, hwnd) {
                Ok(()) => unsafe { PostQuitMessage(0) },
                Err(e) => {
                    SET.with(|c| {
                        if let Some(ref mut st) = *c.borrow_mut() {
                            st.update_status.note = format!("Update install failed: {e}");
                            st.update_status.verified = None;
                        }
                    });
                    unsafe {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                }
            }
        }
    }
}

fn known_provider_vendor(v: &str) -> bool {
    KEY_ENVS.iter().any(|(k, _, _)| *k == v)
        || matches!(
            v,
            "claude" | "google" | "lmstudio" | "vllm" | "ollama" | "fake" | "demo" | "chatgpt" | "codex"
        )
}

/// Accept both `vendor:model` and a bare model id. A bare id (or a model id
/// that itself contains ':', like `qwen/model:free`) uses the current provider
/// vendor, so Custom URL users can paste the model name from their API.
fn normalize_model_spec(input: &str, current_provider: &str, selected_vendor: &str) -> Option<String> {
    let s = input.trim();
    if s.is_empty() {
        return None;
    }
    if let Some((v, m)) = s.split_once(':') {
        let v = v.trim();
        let m = m.trim();
        if !m.is_empty() && known_provider_vendor(&v.to_ascii_lowercase()) {
            let v = if v.eq_ignore_ascii_case("openai-compatible") { "openai-compatible" } else { v };
            return Some(format!("{v}:{m}"));
        }
    }
    let mut vendor = url_vendor_for_ui(current_provider, selected_vendor);
    if matches!(vendor.as_str(), "" | "fake" | "chatgpt" | "codex") {
        vendor = "openai-compatible".into();
    }
    Some(format!("{vendor}:{s}"))
}

fn vendor_for_provider(spec: &str) -> String {
    let (v, _) = split_provider_spec(spec);
    if KEY_ENVS.iter().any(|(k, _, _)| *k == v) {
        return v.to_string();
    }
    match v {
        "claude" => "anthropic".into(),
        "google" => "gemini".into(),
        "lmstudio" | "vllm" => "openai-compatible".into(),
        "ollama" | "fake" | "demo" => v.into(),
        "chatgpt" | "codex" => "openrouter".into(),
        _ => "openrouter".into(),
    }
}

fn url_vendor_for_ui(spec: &str, selected_key_vendor: &str) -> String {
    let (v, _) = split_provider_spec(spec);
    if !v.is_empty() && v != "fake" && v != "chatgpt" {
        return v.to_string();
    }
    if selected_key_vendor != CUSTOM_VENDOR_ID && !selected_key_vendor.is_empty() {
        return selected_key_vendor.to_string();
    }
    "openai-compatible".to_string()
}

fn read_edit_string(hwnd: HWND) -> String {
    unsafe {
        let mut buf = [0u16; 2048];
        let n = GetWindowTextW(hwnd, &mut buf);
        String::from_utf16_lossy(&buf[..n.max(0) as usize]).trim().to_string()
    }
}

fn set_edit_string(hwnd: HWND, val: &str) {
    let w = HSTRING::from(val);
    unsafe {
        let _ = SetWindowTextW(hwnd, &w);
    }
}

fn populate_brain_fields(st: &SettingsUi) {
    let model = if st.settings.provider.trim().is_empty() {
        DEFAULT_PROVIDER_SPEC
    } else {
        st.settings.provider.as_str()
    };
    set_edit_string(st.model_edit, model);

    let uv = url_vendor_for_ui(model, &st.selected_vendor);
    let url_val = st
        .settings
        .base_urls
        .get(&uv)
        .filter(|s| !s.is_empty())
        .map(String::as_str)
        .unwrap_or_else(|| default_base_url(&uv));
    set_edit_string(st.url_edit, url_val);

    let burl = if st.settings.brain_url.trim().is_empty() {
        super::state::DEFAULT_UI_BRAIN_URL
    } else {
        st.settings.brain_url.as_str()
    };
    set_edit_string(st.brain_edit, burl);
}

fn populate_voice_fields(st: &SettingsUi) {
    let stt = if st.settings.stt.trim().is_empty() {
        DEFAULT_STT_SPEC
    } else {
        st.settings.stt.as_str()
    };
    set_edit_string(st.stt_edit, stt);

    let voice = if st.settings.tts_voice.trim().is_empty() && st.settings.tts_engine != "system" {
        if st.settings.tts_engine == "openai" {
            "alloy"
        } else {
            DEFAULT_TTS_VOICE
        }
    } else {
        st.settings.tts_voice.as_str()
    };
    set_edit_string(st.voice_edit, voice);

    let srv = if st.settings.tts_server_url.trim().is_empty() {
        DEFAULT_TTS_SERVER_URL
    } else {
        st.settings.tts_server_url.as_str()
    };
    set_edit_string(st.tts_url_edit, srv);
}

fn sync_child_controls(st: &SettingsUi) {
    let mut rc = RECT::default();
    unsafe {
        let _ = GetClientRect(st.hwnd, &mut rc);
    }
    let w = (rc.right - rc.left).max(740);
    let side_w = 190;
    let x = side_w + 28;
    let rw = w - x - 28;

    let is_brain = st.tab == SettingsTab::BrainKeys;
    let is_voice = st.tab == SettingsTab::VoiceShortcuts;
    let is_notes = st.tab == SettingsTab::NotesUpdates;
    let hide_for_dd = is_brain && st.dropdown_open;
    let show_custom_env = is_brain && !hide_for_dd && st.selected_vendor == CUSTOM_VENDOR_ID;
    let show_tts_url = is_voice && matches!(st.settings.tts_engine.as_str(), "local-server" | "viraj-server");

    unsafe {
        let move_edit = |eh: HWND, ex: i32, ey: i32, ew: i32, eh_px: i32, vis: bool| {
            let _ = SetWindowPos(eh, None, ex, ey, ew.max(40), eh_px, SWP_NOZORDER | SWP_NOACTIVATE);
            let _ = ShowWindow(eh, if vis { SW_SHOW } else { SW_HIDE });
        };
        // Card 1 in BrainKeys (y=58..284)
        move_edit(st.model_edit, x + 100, 177, rw - 294, 18, is_brain);
        move_edit(st.url_edit, x + 100, 213, rw - 268, 18, is_brain && !hide_for_dd);
        move_edit(st.brain_edit, x + 100, 249, rw - 204, 18, is_brain && !hide_for_dd);

        // Card 2 in BrainKeys (y=300..532)
        move_edit(st.custom_env_edit, x + 140, 417, 188, 18, show_custom_env);
        move_edit(st.key_edit, x + 24, 453, rw - 270, 18, is_brain && !hide_for_dd);
        if is_brain {
            // Tell the user which variable the key is saved for (changes with the chip).
            let cue = if st.selected_vendor == CUSTOM_VENDOR_ID {
                format!("Paste key for the custom env var (applies after Save Key)")
            } else {
                match vendor_env_name(&st.selected_vendor) {
                    Some(env) => format!("Paste {} key here", env),
                    None => "Paste API key here".to_string(),
                }
            };
            let cue_w: Vec<u16> = cue.encode_utf16().chain(std::iter::once(0)).collect();
            let _ = SendMessageW(
                st.key_edit,
                EM_SETCUEBANNER,
                Some(WPARAM(1)),
                Some(LPARAM(cue_w.as_ptr() as isize)),
            );
        }

        // VoiceShortcuts edits
        move_edit(st.stt_edit, x + 92, 179, rw - 196, 18, is_voice);
        move_edit(st.voice_edit, x + 92, 433, rw - 262, 18, is_voice);
        move_edit(st.tts_url_edit, x + 92, 509, rw - 192, 18, show_tts_url);

        // NotesUpdates edits (fixed top row inside Card 1)
        move_edit(st.note_app_edit, x + 24, 119, 136, 18, is_notes);
        move_edit(st.note_text_edit, x + 186, 119, rw - 300, 18, is_notes);
    }
}

fn paint_edit_frame(canvas: &Canvas, x: f32, y: f32, w: f32, h: f32, dark: bool) {
    canvas.fill_round_rect(x, y, w, h, 7.0, palette::SURFACE_SUNKEN.resolve(dark));
    canvas.stroke_round_rect(x, y, w, h, 7.0, palette::HAIRLINE_STRONG.resolve(dark), 0.85);
}

fn paint_settings(canvas: &Canvas, w: f32, h: f32) {
    SET.with(|c| {
        let mut b = c.borrow_mut();
        let Some(ref mut st) = *b else {
            return;
        };
        st.hits.clear();
        let dark = resolve_dark(st.settings.theme_mode());
        canvas.fill_rect(0.0, 0.0, w, h, palette::SURFACE.resolve(dark));

        // Left sidebar tabs
        let side_w = 190.0;
        canvas.fill_rect(0.0, 0.0, side_w, h, palette::SURFACE_SUNKEN.resolve(dark));
        canvas.fill_rect(side_w, 0.0, 1.0, h, palette::HAIRLINE.resolve(dark));

        let tabs = [
            (SettingsTab::General, "General"),
            (SettingsTab::Safety, "Modes & Safety"),
            (SettingsTab::BrainKeys, "Brain & Keys"),
            (SettingsTab::Privacy, "Privacy"),
            (SettingsTab::Drawings, "Drawings & Buddy"),
            (SettingsTab::VoiceShortcuts, "Voice & Shortcuts"),
            (SettingsTab::NotesUpdates, "Notes & Updates"),
            (SettingsTab::About, "About"),
        ];
        for (i, (tab, name)) in tabs.iter().enumerate() {
            let ty = 22.0 + i as f32 * 38.0;
            let active = st.tab == *tab;
            let hov = st.hovered == Some(SetHit::Tab(*tab));
            if active {
                canvas.fill_round_rect(12.0, ty, side_w - 24.0, 32.0, radius::FIELD, palette::CANOPY_SOFT.resolve(dark));
            } else if hov {
                canvas.fill_round_rect(12.0, ty, side_w - 24.0, 32.0, radius::FIELD, palette::INK.resolve(dark).with_alpha(0.05));
            }
            let col = if active { palette::CANOPY.resolve(dark) } else { palette::INK.resolve(dark) };
            canvas.draw_text(name, 22.0, ty, side_w - 36.0, 32.0, TypeStyle::Label, col, AlignH::Left, AlignV::Center, false);
            st.hits.push(12.0, ty, side_w - 24.0, 32.0, SetHit::Tab(*tab));
        }

        let x = side_w + 28.0;
        let rw = w - x - 28.0;
        let mut y = 20.0;

        match st.tab {
            SettingsTab::General => {
                header(canvas, x, &mut y, "Appearance & Brain", dark);
                row_button(canvas, x, y, rw, "Theme", &st.settings.theme, st.hovered == Some(SetHit::CycleTheme), dark, &mut st.hits, SetHit::CycleTheme);
                y += 54.0;
                row_switch(canvas, x, y, rw, "Start brain automatically", "Launches freefall serve on loopback with DPAPI keys", st.settings.auto_start_brain, dark, &mut st.hits, SetHit::ToggleAutoStart);
                y += 66.0;
                canvas.fill_round_rect(x, y, rw, 54.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
                canvas.draw_text("Remember task context", x + 16.0, y + 9.0, rw - 224.0, 18.0, TypeStyle::Label, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                canvas.draw_text("Recent tasks and stated preferences stay on this PC", x + 16.0, y + 29.0, rw - 224.0, 16.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                let clear_hov = st.hovered == Some(SetHit::ClearMemory);
                paint_secondary_button(canvas, x + rw - 190.0, y + 13.0, 82.0, 28.0, "Clear", clear_hov, dark);
                st.hits.push(x + rw - 190.0, y + 13.0, 82.0, 28.0, SetHit::ClearMemory);
                let sw = paint_canopy_switch(canvas, x + rw - 48.0, y + 17.0, st.settings.memory_enabled, dark);
                st.hits.push(sw[0], sw[1], sw[2], sw[3], SetHit::ToggleMemory);
                if !st.memory_note.is_empty() {
                    canvas.draw_text(
                        &st.memory_note,
                        x + 16.0,
                        y + 42.0,
                        rw - 32.0,
                        12.0,
                        TypeStyle::Caption,
                        palette::LANDED.resolve(dark),
                        AlignH::Left,
                        AlignV::Center,
                        true,
                    );
                }
                y += 66.0;
                let mic_devices = super::audio_win::microphones();
                let mic_label = microphone_label(st.settings.microphone_device, &mic_devices);
                row_button(canvas, x, y, rw, "Microphone", &mic_label, st.hovered == Some(SetHit::CycleMicrophone), dark, &mut st.hits, SetHit::CycleMicrophone);
                y += 54.0;
                canvas.draw_text("Action pacing", x, y, 180.0, 22.0, TypeStyle::Label, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                y += 24.0;
                let pace = match st.settings.speed_settle {
                    v if v <= 0.25 => 0,
                    v if v >= 0.75 => 2,
                    _ => 1,
                };
                let pace_ids = ["careful", "normal", "fast"];
                paint_segmented_track(
                    canvas,
                    x,
                    y,
                    288.0,
                    30.0,
                    &["Careful", "Normal", "Fast"],
                    Some(pace),
                    dark,
                    &mut st.hits,
                    |idx| SetHit::SetActionPace(pace_ids[idx].into()),
                );
                canvas.draw_text("Careful waits 500 ms after each action; Fast adds no wait.", x, y + 34.0, rw, 20.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                y += 64.0;
                row_button(canvas, x, y, rw, "Onboarding", "Run setup again", st.hovered == Some(SetHit::RunOnboarding), dark, &mut st.hits, SetHit::RunOnboarding);
            }
            SettingsTab::Safety => {
                header(canvas, x, &mut y, "Safety & Modes", dark);
                row_switch(canvas, x, y, rw, "Ask before sending, deleting, paying or passwords", "Everything else runs without asking", st.settings.confirm_risky, dark, &mut st.hits, SetHit::ToggleConfirmRisky);
                y += 66.0;
                row_button(canvas, x, y, rw, "Confirmation countdown", &format!("{} s (click to cycle)", st.settings.countdown_s), st.hovered == Some(SetHit::CycleCountdown), dark, &mut st.hits, SetHit::CycleCountdown);
                y += 54.0;
                row_switch(canvas, x, y, rw, "Allow Drive mode", "Drive uses your real mouse and keyboard; Esc twice stops.", st.settings.drive_consent, dark, &mut st.hits, SetHit::ToggleDriveConsent);
                y += 66.0;
                canvas.fill_round_rect(x, y, rw, 46.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
                canvas.draw_text("Emergency Stop: Esc twice (always active)", x + 14.0, y, rw - 28.0, 46.0, TypeStyle::Label, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                y += 54.0;
                row_button(
                    canvas,
                    x,
                    y,
                    rw,
                    "Pointer tolerance",
                    pointer_tolerance_label(&st.settings.pointer_tolerance),
                    st.hovered == Some(SetHit::CyclePointerTolerance),
                    dark,
                    &mut st.hits,
                    SetHit::CyclePointerTolerance,
                );
                y += 54.0;
                row_switch(canvas, x, y, rw, "Open Freefall at sign-in", "Starts the app for this Windows account", st.settings.launch_at_login, dark, &mut st.hits, SetHit::ToggleLaunchAtLogin);
                if !st.login_note.is_empty() {
                    canvas.draw_text(&st.login_note, x + 12.0, y + 54.0, rw - 24.0, 34.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Top, true);
                }
                y += 66.0;
                let stop_value = if st.settings.stop_hotkey.is_empty() { "None" } else { &st.settings.stop_hotkey };
                let stop_row = ShortcutRecorder::paint_row(canvas, x, y, rw, "Extra stop shortcut", stop_value, st.recorder.recording_stop, dark);
                st.hits.push(stop_row[0], stop_row[1], stop_row[2], stop_row[3], SetHit::RecordStopHotkey);
                canvas.draw_text("Esc twice always remains available as the emergency stop.", x + 8.0, y + 40.0, rw - 16.0, 20.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                if let Some(error) = &st.recorder.error {
                    canvas.draw_text(error, x + 8.0, y + 60.0, rw - 16.0, 28.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Top, true);
                }
            }
            SettingsTab::BrainKeys => {
                header(canvas, x, &mut y, "Provider, Custom Model & DPAPI Keys", dark);
                let ks = KeyStore::default_store();

                // Card 1: Model & Endpoint (y=58..284, h=226)
                let c1y = y;
                canvas.fill_round_rect(x, c1y, rw, 226.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark).with_alpha(0.65));
                canvas.stroke_round_rect(x, c1y, rw, 226.0, radius::CARD, palette::HAIRLINE.resolve(dark), 0.75);
                canvas.draw_text("Model & Endpoint", x + 16.0, c1y + 10.0, 180.0, 22.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);

                let (cur_v, cur_m) = split_provider_spec(&st.settings.provider);
                if cur_v == "gemini" {
                    let gem_specs = [
                        "gemini:gemini-2.5-flash",
                        "gemini:gemini-3.8-flash",
                        "gemini:gemini-4-hydrogen",
                    ];
                    let g_idx = match cur_m {
                        "gemini-3.8-flash" => Some(1),
                        "gemini-4-hydrogen" => Some(2),
                        "gemini-2.5-flash" => Some(0),
                        _ => None,
                    };
                    paint_segmented_track(
                        canvas,
                        x + rw - 318.0,
                        c1y + 8.0,
                        302.0,
                        24.0,
                        &["2.5 Flash", "3.8 Flash", "4 Hydrogen"],
                        g_idx,
                        dark,
                        &mut st.hits,
                        |idx| SetHit::SelectPreset(gem_specs[idx].into()),
                    );
                }

                let presets = [
                    ("openrouter:google/gemini-3.1-flash-lite", "OpenRouter"),
                    ("openai:gpt-5.4", "OpenAI"),
                    ("anthropic:claude-sonnet-4-6", "Anthropic"),
                    ("gemini:gemini-2.5-flash", "Gemini"),
                    ("groq:qwen/qwen3.8-27b", "Groq Vision"),
                    ("deepseek:deepseek-chat", "DeepSeek"),
                    ("ollama:qwen2.5vl", "Ollama"),
                    ("lmstudio:qwen2.5-vl-7b-instruct", "LM Studio"),
                    ("openai-compatible:gpt-4o", "Custom URL"),
                    ("fake:demo", "Demo"),
                ];
                let pw = (rw - 32.0 - 4.0 * 8.0) / 5.0;
                for (i, (spec, lbl)) in presets.iter().enumerate() {
                    let px = x + 16.0 + (i % 5) as f32 * (pw + 8.0);
                    let py = c1y + 38.0 + (i / 5) as f32 * 36.0;
                    let (pv, _) = split_provider_spec(spec);
                    let sel = cur_v == pv;
                    let hov = st.hovered == Some(SetHit::SelectPreset((*spec).into()));
                    let dot = if matches!(pv, "ollama" | "lmstudio" | "fake") {
                        None
                    } else if ks.has(pv) {
                        Some(palette::LANDED.resolve(dark))
                    } else {
                        None
                    };
                    paint_pill_chip(canvas, px, py, pw, 28.0, lbl, sel, hov, dot, dark);
                    st.hits.push(px, py, pw, 28.0, SetHit::SelectPreset((*spec).into()));
                }

                // Inputs aligned at y = 172, 208, 244
                let uv = url_vendor_for_ui(&st.settings.provider, &st.selected_vendor);
                canvas.draw_text("Model spec", x + 16.0, 172.0, 74.0, 28.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                paint_edit_frame(canvas, x + 92.0, 172.0, rw - 278.0, 28.0, dark);
                let dd_lbl = if st.model_loading {
                    "Loading…".to_string()
                } else if let Some(ref cat) = st.catalog
                    && cat.ok
                    && cat.vendor == uv
                    && !cat.models.is_empty()
                {
                    format!("Free ({}) ▾", cat.models.len())
                } else {
                    "Models ▾".to_string()
                };
                let dd_selected = st.dropdown_open;
                let dd_hov = st.hovered == Some(SetHit::ToggleModelDropdown);
                paint_pill_chip(canvas, x + rw - 178.0, 172.0, 84.0, 28.0, &dd_lbl, dd_selected, dd_hov, None, dark);
                st.hits.push(x + rw - 178.0, 172.0, 84.0, 28.0, SetHit::ToggleModelDropdown);
                paint_primary_button(canvas, x + rw - 88.0, 172.0, 72.0, 28.0, "Apply", st.hovered == Some(SetHit::ApplyModelSpec), dark);
                st.hits.push(x + rw - 88.0, 172.0, 72.0, 28.0, SetHit::ApplyModelSpec);
                canvas.draw_text("Base URL", x + 16.0, 208.0, 74.0, 28.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                paint_edit_frame(canvas, x + 92.0, 208.0, rw - 252.0, 28.0, dark);
                paint_secondary_button(canvas, x + rw - 152.0, 208.0, 70.0, 28.0, "Save URL", st.hovered == Some(SetHit::SaveBaseUrl), dark);
                st.hits.push(x + rw - 152.0, 208.0, 70.0, 28.0, SetHit::SaveBaseUrl);
                paint_secondary_button(canvas, x + rw - 76.0, 208.0, 60.0, 28.0, "Reset", st.hovered == Some(SetHit::ResetBaseUrl), dark);
                st.hits.push(x + rw - 76.0, 208.0, 60.0, 28.0, SetHit::ResetBaseUrl);

                canvas.draw_text("Brain WS", x + 16.0, 244.0, 74.0, 28.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                paint_edit_frame(canvas, x + 92.0, 244.0, rw - 188.0, 28.0, dark);
                paint_secondary_button(canvas, x + rw - 88.0, 244.0, 72.0, 28.0, "Connect", st.hovered == Some(SetHit::ApplyBrainUrl), dark);
                st.hits.push(x + rw - 88.0, 244.0, 72.0, 28.0, SetHit::ApplyBrainUrl);

                // Card 2: DPAPI Encrypted API Keys (y=300..532, h=232)
                let c2y = 300.0;
                canvas.fill_round_rect(x, c2y, rw, 232.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark).with_alpha(0.65));
                canvas.stroke_round_rect(x, c2y, rw, 232.0, radius::CARD, palette::HAIRLINE.resolve(dark), 0.75);
                canvas.draw_text("API Keys (Encrypted Windows DPAPI Vault)", x + 16.0, c2y + 10.0, 310.0, 20.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);

                if st.selected_vendor != CUSTOM_VENDOR_ID {
                    let env_lbl = vendor_env_name(&st.selected_vendor).unwrap_or_default();
                    let status_txt = match ks.source(&st.selected_vendor) {
                        Some("app") => format!("• {env_lbl} saved"),
                        Some("env") => format!("• {env_lbl} env active"),
                        _ => format!("• {env_lbl} not set"),
                    };
                    let col = if ks.has(&st.selected_vendor) {
                        palette::LANDED.resolve(dark)
                    } else {
                        palette::INK3.resolve(dark)
                    };
                    canvas.draw_text(&status_txt, x + rw - 230.0, c2y + 10.0, 214.0, 20.0, TypeStyle::Caption, col, AlignH::Right, AlignV::Center, false);
                }

                let mut vendors: Vec<(&str, &str)> = KEY_ENVS.iter().map(|(v, _, _)| (*v, *v)).collect();
                vendors.push((CUSTOM_VENDOR_ID, "Custom Env"));
                let kw = (rw - 32.0 - 4.0 * 8.0) / 5.0;
                for (i, (vid, lbl)) in vendors.iter().enumerate() {
                    let kx = x + 16.0 + (i % 5) as f32 * (kw + 8.0);
                    let ky = c2y + 38.0 + (i / 5) as f32 * 36.0;
                    let sel = st.selected_vendor == *vid;
                    let hov = st.hovered == Some(SetHit::SelectVendor((*vid).into()));
                    let dot = if *vid == CUSTOM_VENDOR_ID {
                        None
                    } else {
                        match ks.source(vid) {
                            Some("app") => Some(palette::LANDED.resolve(dark)),
                            Some("env") => Some(palette::SKY.resolve(dark)),
                            _ => None,
                        }
                    };
                    let short = if *vid == "openai-compatible" { "compatible" } else { lbl };
                    paint_pill_chip(canvas, kx, ky, kw, 28.0, short, sel, hov, dot, dark);
                    st.hits.push(kx, ky, kw, 28.0, SetHit::SelectVendor((*vid).into()));
                }

                if st.selected_vendor == CUSTOM_VENDOR_ID {
                    canvas.draw_text("Custom env var:", x + 16.0, 412.0, 114.0, 28.0, TypeStyle::Caption, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                    paint_edit_frame(canvas, x + 132.0, 412.0, 204.0, 28.0, dark);
                    let custom_list = ks.list_custom_entries();
                    if !custom_list.is_empty() {
                        let names: Vec<String> = custom_list.into_iter().map(|(_, e)| e).collect();
                        canvas.draw_text(
                            &format!("Saved: {}", names.join(", ")),
                            x + 344.0,
                            412.0,
                            rw - 360.0,
                            28.0,
                            TypeStyle::Caption,
                            palette::LANDED.resolve(dark),
                            AlignH::Left,
                            AlignV::Center,
                            false,
                        );
                    }
                } else {
                    let env_lbl = vendor_env_name(&st.selected_vendor).unwrap_or_default();
                    let status_txt = match ks.source(&st.selected_vendor) {
                        Some("app") => format!("{env_lbl}: saved in Windows DPAPI vault"),
                        Some("env") => format!("{env_lbl}: active from Windows environment"),
                        _ => format!("{env_lbl}: paste key below and click Save Key"),
                    };
                    let col = if ks.has(&st.selected_vendor) { palette::LANDED.resolve(dark) } else { palette::INK2.resolve(dark) };
                    canvas.draw_text(&status_txt, x + 16.0, 416.0, rw - 32.0, 22.0, TypeStyle::Caption, col, AlignH::Left, AlignV::Center, false);
                }

                // API Key input row (y=448..476)
                paint_edit_frame(canvas, x + 16.0, 448.0, rw - 254.0, 28.0, dark);
                let eye_lbl = if st.show_key { "Hide" } else { "Show" };
                paint_secondary_button(canvas, x + rw - 230.0, 448.0, 56.0, 28.0, eye_lbl, st.hovered == Some(SetHit::ToggleShowKey), dark);
                st.hits.push(x + rw - 230.0, 448.0, 56.0, 28.0, SetHit::ToggleShowKey);
                paint_primary_button(canvas, x + rw - 168.0, 448.0, 74.0, 28.0, "Save Key", st.hovered == Some(SetHit::SaveKey), dark);
                st.hits.push(x + rw - 168.0, 448.0, 74.0, 28.0, SetHit::SaveKey);
                paint_secondary_button(canvas, x + rw - 88.0, 448.0, 72.0, 28.0, "Remove", st.hovered == Some(SetHit::RemoveKey), dark);
                st.hits.push(x + rw - 88.0, 448.0, 72.0, 28.0, SetHit::RemoveKey);

                let key_chip = if st.selected_vendor == CUSTOM_VENDOR_ID {
                    "custom env var".to_string()
                } else {
                    format!("'{}'", st.selected_vendor)
                };
                let tip = if st.selected_vendor != CUSTOM_VENDOR_ID && st.selected_vendor != uv && uv != "chatgpt" && uv != "fake" {
                    format!("Model '{uv}' uses chip '{uv}' for its key, but '{key_chip}' is selected. Click '{uv}' under API Keys, then Save Key.")
                } else {
                    format!("Model uses '{uv}'. The key below is saved for the {key_chip} chip. For a custom endpoint pick 'Custom URL', enter Base URL and Save URL, then Save Key.")
                };
                let note_msg = if !st.key_note.is_empty() {
                    st.key_note.as_str()
                } else if !st.brain_note.is_empty() {
                    st.brain_note.as_str()
                } else {
                    tip.as_str()
                };
                canvas.draw_text(note_msg, x + 16.0, 488.0, rw - 32.0, 34.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Top, true);

                // Row 3: Codex / Claude CLIs
                paint_secondary_button(canvas, x, 548.0, 250.0, 30.0, "Detect Codex / Claude / Antigravity", st.hovered == Some(SetHit::RefreshClis), dark);
                st.hits.push(x, 548.0, 250.0, 30.0, SetHit::RefreshClis);
                paint_secondary_button(canvas, x + 262.0, 548.0, 186.0, 30.0, "Use ChatGPT Plan (Codex)", st.hovered == Some(SetHit::UseChatGptPlan), dark);
                st.hits.push(x + 262.0, 548.0, 186.0, 30.0, SetHit::UseChatGptPlan);
                for (i, line) in st.cli_summary.iter().take(3).enumerate() {
                    canvas.draw_text(line, x, 588.0 + i as f32 * 20.0, rw, 20.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                }

                if st.dropdown_open {
                    paint_model_dropdown(canvas, st, x + 16.0, 204.0, rw - 32.0, (h - 220.0).min(388.0), &uv, w, h, dark);
                }
            }
            SettingsTab::Privacy => {
                header(canvas, x, &mut y, "What leaves your PC", dark);
                row_button(
                    canvas,
                    x,
                    y,
                    rw,
                    "Capture Scope",
                    if st.settings.capture_mode == CaptureScopeMode::App { "Private mode: one app" } else { "Whole screen" },
                    st.hovered == Some(SetHit::SetCaptureScreen) || st.hovered == Some(SetHit::SetCapturePrivate),
                    dark,
                    &mut st.hits,
                    if st.settings.capture_mode == CaptureScopeMode::App { SetHit::SetCaptureScreen } else { SetHit::SetCapturePrivate },
                );
                y += 56.0;
                let app_lbl = if st.settings.private_app.is_empty() { "Pick an app…".into() } else { st.settings.private_app.clone() };
                row_button(canvas, x, y, rw, "Private app", &app_lbl, st.hovered == Some(SetHit::CyclePrivateApp), dark, &mut st.hits, SetHit::CyclePrivateApp);
                y += 64.0;
                canvas.draw_text(
                    "In Private mode, only that app's windows are captured and masked on black. Password fields (IsPassword) are never read or acted on.",
                    x,
                    y,
                    rw,
                    56.0,
                    TypeStyle::Callout,
                    palette::INK2.resolve(dark),
                    AlignH::Left,
                    AlignV::Top,
                    true,
                );
            }
            SettingsTab::Drawings => {
                header(canvas, x, &mut y, "Drawings & Companion Drop", dark);
                row_switch(canvas, x, y, rw, "Show companion Drop", "Floating indicator that follows actions", st.settings.show_buddy, dark, &mut st.hits, SetHit::ToggleShowBuddy);
                y += 66.0;
                row_switch(canvas, x, y, rw, "Follow my cursor", "Rests beside your pointer when idle", st.settings.follow_cursor, dark, &mut st.hits, SetHit::ToggleFollowCursor);
                y += 66.0;
                row_switch(canvas, x, y, rw, "Let Freefall draw on screen", "Boxes, arrows, steps, notes and answer cards", st.settings.drawing_on, dark, &mut st.hits, SetHit::ToggleDrawingOn);
                y += 66.0;
                row_switch(canvas, x, y, rw, "Let the model see its drawings", "On: drawings are in the screenshots, so it can check where it drew. Private mode never includes them", st.settings.drawings_visible, dark, &mut st.hits, SetHit::ToggleDrawingsVisible);
                y += 66.0;
                row_switch(canvas, x, y, rw, "Let the model see Freefall", "Off: the buddy, pills and popover are hidden from screen capture", st.settings.let_model_see_freefall, dark, &mut st.hits, SetHit::ToggleSeeFreefall);
                y += 74.0;

                canvas.draw_text("Buddy glide speed", x, y, 180.0, 22.0, TypeStyle::Label, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                y += 28.0;
                let sp_idx = match st.settings.cursor_speed.as_str() {
                    "slow" => Some(0),
                    "fast" => Some(2),
                    _ => Some(1),
                };
                let sp_keys = ["slow", "normal", "fast"];
                paint_segmented_track(
                    canvas,
                    x,
                    y,
                    288.0,
                    30.0,
                    &["Slow", "Normal", "Fast"],
                    sp_idx,
                    dark,
                    &mut st.hits,
                    |idx| SetHit::SetBuddySpeed(sp_keys[idx].into()),
                );
            }
            SettingsTab::VoiceShortcuts => {
                header(canvas, x, &mut y, "Voice, Whisper STT & Edge-TTS", dark);
                let ks = KeyStore::default_store();

                // Card 1: Whisper & Speech-to-Text (y = 58..254, h = 196)
                let c1y = y;
                canvas.fill_round_rect(x, c1y, rw, 196.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark).with_alpha(0.65));
                canvas.stroke_round_rect(x, c1y, rw, 196.0, radius::CARD, palette::HAIRLINE.resolve(dark), 0.75);
                canvas.draw_text("Speech-to-Text", x + 16.0, c1y + 10.0, 180.0, 22.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);

                let stt_vendor = split_provider_spec(&st.settings.stt).0;
                let key_vendor = match stt_vendor {
                    "groq" | "openai" | "gemini" | "deepgram" | "deepseek" => Some(stt_vendor),
                    _ => None,
                };
                let has_key = key_vendor.is_some_and(|v| ks.has(v));
                if let Some(key_vendor) = key_vendor {
                    let key_btn = match (key_vendor, has_key) {
                        ("groq", true) => "Groq Key Ready",
                        ("groq", false) => "Add Groq Key…",
                        ("gemini", true) => "Gemini Key Ready",
                        ("gemini", false) => "Add Gemini Key…",
                        ("openai", true) => "OpenAI Key Ready",
                        ("openai", false) => "Add OpenAI Key…",
                        ("deepgram", true) => "Deepgram Ready",
                        ("deepseek", true) => "DeepSeek Ready",
                        _ => "Add STT Key…",
                    };
                    paint_secondary_button(canvas, x + rw - 166.0, c1y + 9.0, 150.0, 24.0, key_btn, st.hovered == Some(SetHit::OpenSttKey(key_vendor.into())), dark);
                    st.hits.push(x + rw - 166.0, c1y + 9.0, 150.0, 24.0, SetHit::OpenSttKey(key_vendor.into()));
                }

                let stt_presets = [
                    ("groq:whisper-large-v3-turbo", "Groq Whisper Turbo"),
                    ("gemini:gemini-2.5-flash", "Gemini Audio STT"),
                    ("openai:gpt-4o-mini-transcribe", "OpenAI Transcribe"),
                    ("whisper-local:whisper-1", "Local Whisper (:8178)"),
                    ("parakeet:v3", "Parakeet (on this PC)"),
                    ("canary:180m-flash", "Canary (on this PC)"),
                    ("whisper:small", "Whisper Small (on this PC)"),
                    ("whisper:turbo", "Whisper Turbo (on this PC)"),
                    ("google-free", "Free Google STT"),
                ];
                let pw = (rw - 32.0 - 16.0) / 3.0;
                for (i, (spec, label)) in stt_presets.iter().enumerate() {
                    let px = x + 16.0 + (i % 3) as f32 * (pw + 8.0);
                    let py = c1y + 38.0 + (i / 3) as f32 * 26.0;
                    let active = st.settings.stt == *spec;
                    let hov = st.hovered == Some(SetHit::SelectSttPreset((*spec).into()));
                    let local_ready = st.speech_status.is_ready(spec);
                    let dot = if active && (has_key || local_ready || matches!(*spec, "google-free" | "whisper-local:whisper-1")) {
                        Some(palette::LANDED.resolve(dark))
                    } else {
                        None
                    };
                    paint_pill_chip(canvas, px, py, pw, 24.0, label, active, hov, dot, dark);
                    st.hits.push(px, py, pw, 24.0, SetHit::SelectSttPreset((*spec).into()));
                }

                // STT spec row (y = 174..202)
                canvas.draw_text("STT spec", x + 16.0, 174.0, 66.0, 28.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                paint_edit_frame(canvas, x + 84.0, 174.0, rw - 180.0, 28.0, dark);
                paint_primary_button(canvas, x + rw - 88.0, 174.0, 72.0, 28.0, "Apply", st.hovered == Some(SetHit::ApplySttSpec), dark);
                st.hits.push(x + rw - 88.0, 174.0, 72.0, 28.0, SetHit::ApplySttSpec);

                // Language segmented track (y = 212..240)
                canvas.draw_text("Language", x + 16.0, 212.0, 66.0, 28.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                let lang_label = stt_language_label(&st.settings.stt_language);
                paint_secondary_button(
                    canvas,
                    x + 84.0,
                    212.0,
                    224.0,
                    28.0,
                    &format!("{lang_label} ▾"),
                    st.hovered == Some(SetHit::ToggleSttLangDropdown),
                    dark,
                );
                st.hits.push(x + 84.0, 212.0, 224.0, 28.0, SetHit::ToggleSttLangDropdown);
                if is_local_speech_model(&st.settings.stt) {
                    let ready = st.speech_status.is_ready(&st.settings.stt);
                    let act_lbl = if ready { "Remove model" } else { "Download model" };
                    let install_hovered = matches!(&st.hovered, Some(SetHit::InstallSpeechModel(spec)) if spec == &st.settings.stt);
                    paint_secondary_button(canvas, x + rw - 134.0, 212.0, 118.0, 28.0, act_lbl, install_hovered, dark);
                    st.hits.push(x + rw - 134.0, 212.0, 118.0, 28.0, SetHit::InstallSpeechModel(st.settings.stt.clone()));
                } else {
                    let stt_hint = match stt_vendor {
                        "groq" if has_key => "Groq Turbo ready (HI + EN)",
                        "groq" => "Add Groq Key or switch STT",
                        "gemini" if has_key => "Gemini ready — 1 key for all",
                        "gemini" => "Add Gemini Key in Brain & Keys",
                        "google-free" | "viraj" => "Zero-key fallback active",
                        "whisper-local" => "Local server 127.0.0.1:8178",
                        _ => "Ready with matching key",
                    };
                    let stt_col = if has_key || matches!(stt_vendor, "google-free" | "viraj" | "whisper-local") {
                        palette::LANDED.resolve(dark)
                    } else {
                        palette::INK2.resolve(dark)
                    };
                    canvas.draw_text(stt_hint, x + 318.0, 212.0, rw - 334.0, 28.0, TypeStyle::Caption, stt_col, AlignH::Right, AlignV::Center, false);
                }

                // Card 2: Spoken Replies & Edge Neural TTS (y = 270..514 or 550)
                let c2y = 270.0;
                let has_srv = matches!(st.settings.tts_engine.as_str(), "local-server" | "viraj-server");
                let c2h = if has_srv { 276.0 } else { 238.0 };
                if st.settings.tts_engine == "system" {
                    st.system_voice_page = st
                        .system_voice_page
                        .min(st.system_voices.len().div_ceil(5).saturating_sub(1));
                }
                canvas.fill_round_rect(x, c2y, rw, c2h, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark).with_alpha(0.65));
                canvas.stroke_round_rect(x, c2y, rw, c2h, radius::CARD, palette::HAIRLINE.resolve(dark), 0.75);
                canvas.draw_text("Spoken Replies", x + 16.0, c2y + 10.0, 280.0, 20.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);

                let tts_setup_lbl = if st.tts_status.edge_tts && st.tts_status.speech_recognition {
                    "Voices installed"
                } else {
                    "Setup voices"
                };
                paint_secondary_button(canvas, x + rw - 188.0, c2y + 9.0, 128.0, 24.0, tts_setup_lbl, st.hovered == Some(SetHit::SetupTts), dark);
                st.hits.push(x + rw - 188.0, c2y + 9.0, 128.0, 24.0, SetHit::SetupTts);
                let sw = paint_canopy_switch(canvas, x + rw - 48.0, c2y + 12.0, st.settings.voice_on, dark);
                st.hits.push(sw[0], sw[1], sw[2], sw[3], SetHit::ToggleVoiceOn);

                canvas.draw_text("Engine", x + 16.0, 314.0, 66.0, 28.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                let eng_ids = ["edge", "local-server", "system", "openai"];
                let eng_idx = if matches!(st.settings.tts_engine.as_str(), "local-server" | "viraj-server") {
                    Some(1)
                } else {
                    eng_ids.iter().position(|e| *e == st.settings.tts_engine).or(Some(0))
                };
                paint_segmented_track(
                    canvas,
                    x + 84.0,
                    314.0,
                    rw - 100.0,
                    28.0,
                    &["Edge-TTS", "Local Server", "Windows Offline", "OpenAI Cloud"],
                    eng_idx,
                    dark,
                    &mut st.hits,
                    |idx| SetHit::SelectTtsEngine(eng_ids[idx].into()),
                );

                let voices: Vec<(String, String)> = if st.settings.tts_engine == "openai" {
                    ["alloy", "ash", "ballad", "coral", "echo", "sage", "shimmer", "verse", "marin", "cedar"]
                        .into_iter()
                        .map(|voice| (voice.into(), voice[..1].to_uppercase() + &voice[1..]))
                        .collect()
                } else if st.settings.tts_engine == "system" {
                    let mut local = vec![(String::new(), "Windows default".into())];
                    local.extend(st.system_voices.iter().skip(st.system_voice_page * 5).take(5).cloned());
                    local
                } else {
                    [
                        ("en-US-ChristopherNeural", "Christopher (US)"),
                        ("en-US-AriaNeural", "Aria (US)"),
                        ("en-IN-PrabhatNeural", "Prabhat (IN)"),
                        ("en-IN-NeerjaNeural", "Neerja (IN)"),
                        ("hi-IN-MadhurNeural", "Madhur (HI)"),
                        ("hi-IN-SwaraNeural", "Swara (HI)"),
                    ].into_iter().map(|(id, label)| (id.into(), label.into())).collect()
                };
                let voice_cols = if st.settings.tts_engine == "openai" { 4 } else { 3 };
                let voice_w = (rw - 32.0 - (voice_cols - 1) as f32 * 8.0) / voice_cols as f32;
                for (i, (vid, lbl)) in voices.iter().enumerate() {
                    let vx = x + 16.0 + (i % voice_cols) as f32 * (voice_w + 8.0);
                    let vy = 350.0 + (i / voice_cols) as f32 * 26.0;
                    let active = st.settings.tts_voice == *vid;
                    let hov = st.hovered == Some(SetHit::SelectTtsVoice(vid.clone()));
                    paint_pill_chip(canvas, vx, vy, voice_w, 24.0, lbl, active, hov, None, dark);
                    st.hits.push(vx, vy, voice_w, 24.0, SetHit::SelectTtsVoice(vid.clone()));
                }
                if st.settings.tts_engine == "system" && st.system_voices.len() > 5 {
                    let pages = st.system_voices.len().div_ceil(5);
                    let page = st.system_voice_page.min(pages.saturating_sub(1));
                    canvas.draw_text(
                        &format!("Installed voices · page {} of {pages}", page + 1),
                        x + 16.0,
                        402.0,
                        rw - 188.0,
                        24.0,
                        TypeStyle::Caption,
                        palette::INK2.resolve(dark),
                        AlignH::Left,
                        AlignV::Center,
                        false,
                    );
                    paint_secondary_button(canvas, x + rw - 164.0, 402.0, 68.0, 24.0, "Previous", st.hovered == Some(SetHit::PreviousSystemVoicePage), dark);
                    st.hits.push(x + rw - 164.0, 402.0, 68.0, 24.0, SetHit::PreviousSystemVoicePage);
                    paint_secondary_button(canvas, x + rw - 88.0, 402.0, 72.0, 24.0, "Next", st.hovered == Some(SetHit::NextSystemVoicePage), dark);
                    st.hits.push(x + rw - 88.0, 402.0, 72.0, 24.0, SetHit::NextSystemVoicePage);
                }

                // Voice custom ID row (y = 428..456)
                canvas.draw_text("Voice", x + 16.0, 428.0, 66.0, 28.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                paint_edit_frame(canvas, x + 84.0, 428.0, rw - 246.0, 28.0, dark);
                paint_secondary_button(canvas, x + rw - 154.0, 428.0, 62.0, 28.0, "Save", st.hovered == Some(SetHit::ApplyVoiceSpec), dark);
                st.hits.push(x + rw - 154.0, 428.0, 62.0, 28.0, SetHit::ApplyVoiceSpec);
                paint_primary_button(canvas, x + rw - 86.0, 428.0, 70.0, 28.0, "   Test", st.hovered == Some(SetHit::TestTtsVoice), dark);
                paint_play_icon(canvas, x + rw - 69.0, 442.0, 4.0, Rgba::WHITE);
                st.hits.push(x + rw - 86.0, 428.0, 70.0, 28.0, SetHit::TestTtsVoice);

                // Speed segmented track (y = 466..494)
                canvas.draw_text("Speed", x + 16.0, 466.0, 66.0, 28.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                let rate_vals = ["-20%", "+0%", "+20%", "+35%"];
                let rate_idx = rate_vals.iter().position(|r| *r == st.settings.tts_rate).or(Some(1));
                paint_segmented_track(
                    canvas,
                    x + 84.0,
                    466.0,
                    244.0,
                    28.0,
                    &["Slow", "Normal", "Fast", "Rapid"],
                    rate_idx,
                    dark,
                    &mut st.hits,
                    |idx| SetHit::SetTtsRate(rate_vals[idx].into()),
                );

                let note_txt = if st.settings.tts_engine == "openai" && !KeyStore::default_store().has("openai") {
                    "Add an OpenAI key. Reply text goes to OpenAI; speech is AI-generated. Windows Offline is the fallback."
                } else if st.settings.tts_engine == "openai" {
                    "OpenAI Cloud sends reply text to OpenAI; spoken audio is AI-generated."
                } else if !st.speech_note.is_empty() {
                    st.speech_note.as_str()
                } else {
                    st.tts_status.detail.as_str()
                };
                canvas.draw_text(note_txt, x + 336.0, 466.0, rw - 352.0, 28.0, TypeStyle::Caption, palette::LANDED.resolve(dark), AlignH::Right, AlignV::Center, true);

                if has_srv {
                    canvas.draw_text("Server", x + 16.0, 504.0, 66.0, 28.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                    paint_edit_frame(canvas, x + 84.0, 504.0, rw - 176.0, 28.0, dark);
                    paint_secondary_button(canvas, x + rw - 84.0, 504.0, 68.0, 28.0, "Apply", st.hovered == Some(SetHit::ApplyTtsServerUrl), dark);
                    st.hits.push(x + rw - 84.0, 504.0, 68.0, 28.0, SetHit::ApplyTtsServerUrl);
                }

                // Shortcuts section cleanly below Card 2
                let sy = c2y + c2h + 16.0;
                let r1 = ShortcutRecorder::paint_row(canvas, x, sy, rw, "Open Freefall", &st.settings.open_hotkey, st.recorder.recording_open, dark);
                st.hits.push(r1[0], r1[1], r1[2], r1[3], SetHit::RecordOpenHotkey);
                let r2 = ShortcutRecorder::paint_row(canvas, x, sy + 48.0, rw, "Push to talk", &st.settings.talk_hotkey, st.recorder.recording_talk, dark);
                st.hits.push(r2[0], r2[1], r2[2], r2[3], SetHit::RecordTalkHotkey);
                paint_secondary_button(canvas, x, sy + 96.0, 138.0, 28.0, "Restore Defaults", st.hovered == Some(SetHit::ResetHotkeys), dark);
                st.hits.push(x, sy + 96.0, 138.0, 28.0, SetHit::ResetHotkeys);
                if st.recorder.recording_open || st.recorder.recording_talk {
                    canvas.draw_text("Press new shortcut now, or Esc to cancel.", x + 150.0, sy + 96.0, rw - 150.0, 28.0, TypeStyle::Caption, palette::CANOPY.resolve(dark), AlignH::Left, AlignV::Center, false);
                }
            }
            SettingsTab::NotesUpdates => {
                header(canvas, x, &mut y, "Per-app Notes & Updates", dark);

                // Card 1: Per-app notes (y=58..366)
                canvas.fill_round_rect(x, y, rw, 308.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark).with_alpha(0.65));
                canvas.stroke_round_rect(x, y, rw, 308.0, radius::CARD, palette::HAIRLINE.resolve(dark), 0.75);
                canvas.draw_text("App-specific instructions", x + 16.0, y + 12.0, rw - 32.0, 20.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);

                canvas.draw_text("App exe", x + 16.0, 94.0, 146.0, 16.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                canvas.draw_text("Instruction for Freefall", x + 178.0, 94.0, rw - 284.0, 16.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                paint_edit_frame(canvas, x + 16.0, 114.0, 152.0, 28.0, dark);
                paint_edit_frame(canvas, x + 178.0, 114.0, rw - 284.0, 28.0, dark);
                paint_primary_button(canvas, x + rw - 98.0, 114.0, 82.0, 28.0, "Add Note", st.hovered == Some(SetHit::AddAppNote), dark);
                st.hits.push(x + rw - 98.0, 114.0, 82.0, 28.0, SetHit::AddAppNote);

                if !st.notes_msg.is_empty() {
                    canvas.draw_text(&st.notes_msg, x + 16.0, 148.0, rw - 32.0, 20.0, TypeStyle::Caption, palette::LANDED.resolve(dark), AlignH::Left, AlignV::Center, false);
                }

                if !st.notes_loaded {
                    canvas.draw_text("Notes are available after the brain responds.", x + 16.0, 174.0, rw - 32.0, 36.0, TypeStyle::Callout, palette::INK2.resolve(dark), AlignH::Left, AlignV::Top, true);
                } else if st.notes_store.notes.is_empty() {
                    canvas.draw_text("No per-app notes yet. Example: notepad -> Always save inside Documents.", x + 16.0, 174.0, rw - 32.0, 36.0, TypeStyle::Callout, palette::INK2.resolve(dark), AlignH::Left, AlignV::Top, true);
                } else {
                    let mut ny = 174.0;
                    let pages = st.notes_store.notes.len().div_ceil(6);
                    st.notes_page = st.notes_page.min(pages.saturating_sub(1));
                    for (app, lines) in st.notes_store.notes.iter().skip(st.notes_page * 6).take(6) {
                        canvas.draw_text(&format!("{app}: {}", lines.join("; ")), x + 16.0, ny, rw - 102.0, 24.0, TypeStyle::Callout, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                        paint_secondary_button(canvas, x + rw - 78.0, ny, 62.0, 24.0, "Delete", st.hovered == Some(SetHit::RemoveAppNote(app.clone())), dark);
                        st.hits.push(x + rw - 78.0, ny, 62.0, 24.0, SetHit::RemoveAppNote(app.clone()));
                        ny += 28.0;
                    }
                    if pages > 1 {
                        paint_secondary_button(canvas, x + 16.0, 342.0, 62.0, 20.0, "Previous", st.hovered == Some(SetHit::NotesPagePrevious), dark);
                        paint_secondary_button(canvas, x + 84.0, 342.0, 48.0, 20.0, "Next", st.hovered == Some(SetHit::NotesPageNext), dark);
                        canvas.draw_text(&format!("{} / {pages}", st.notes_page + 1), x + 140.0, 342.0, 70.0, 20.0, TypeStyle::Caption, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                        st.hits.push(x + 16.0, 342.0, 62.0, 20.0, SetHit::NotesPagePrevious);
                        st.hits.push(x + 84.0, 342.0, 48.0, 20.0, SetHit::NotesPageNext);
                    }
                }

                // Card 2: Updates
                let uy = y + 324.0;
                canvas.fill_round_rect(x, uy, rw, 108.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
                canvas.draw_text(&format!("Freefall for Windows v{}", st.update_status.current), x + 16.0, uy + 14.0, rw - 144.0, 20.0, TypeStyle::Headline, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                canvas.draw_text(&st.update_status.note, x + 16.0, uy + 40.0, rw - 144.0, 40.0, TypeStyle::Callout, palette::INK2.resolve(dark), AlignH::Left, AlignV::Top, true);
                let update_action = if st.update_status.downloading {
                    "Downloading…"
                } else if st.update_status.verified.is_some() {
                    "Install"
                } else if st.update_status.update_available && st.update_status.installable {
                    "Download"
                } else {
                    "Check now"
                };
                paint_secondary_button(canvas, x + rw - 126.0, uy + 14.0, 110.0, 28.0, update_action, st.hovered == Some(SetHit::CheckUpdates), dark);
                st.hits.push(x + rw - 126.0, uy + 14.0, 110.0, 28.0, SetHit::CheckUpdates);
                paint_secondary_button(canvas, x + rw - 126.0, uy + 50.0, 110.0, 28.0, "Releases…", st.hovered == Some(SetHit::OpenReleases), dark);
                st.hits.push(x + rw - 126.0, uy + 50.0, 110.0, 28.0, SetHit::OpenReleases);
            }
            SettingsTab::About => {
                header(canvas, x, &mut y, "About", dark);
                canvas.fill_round_rect(x, y, rw, 128.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
                canvas.draw_text("Freefall", x + 20.0, y + 14.0, 220.0, 30.0, TypeStyle::Title, palette::INK.resolve(dark), AlignH::Left, AlignV::Center, false);
                canvas.draw_text(&format!("Version {}", env!("CARGO_PKG_VERSION")), x + 20.0, y + 46.0, 260.0, 20.0, TypeStyle::Callout, palette::INK2.resolve(dark), AlignH::Left, AlignV::Center, false);
                canvas.draw_text(
                    "Open source, model-agnostic. A voice and screen computer-use agent for Windows.\nSettings are saved on this PC. Esc twice always stops everything.",
                    x + 20.0,
                    y + 72.0,
                    rw - 40.0,
                    44.0,
                    TypeStyle::Callout,
                    palette::INK2.resolve(dark),
                    AlignH::Left,
                    AlignV::Top,
                    true,
                );
                y += 144.0;
                row_button(canvas, x, y, rw, "Onboarding", "Run onboarding again", st.hovered == Some(SetHit::RunOnboarding), dark, &mut st.hits, SetHit::RunOnboarding);
            }
        }
        if st.tab == SettingsTab::VoiceShortcuts && st.stt_language_dropdown_open {
            paint_stt_language_dropdown(canvas, st, x + 84.0, 244.0, w, h, dark);
        }
    });
}

fn paint_stt_language_dropdown(
    canvas: &Canvas,
    st: &mut SettingsUi,
    x: f32,
    y: f32,
    win_w: f32,
    win_h: f32,
    dark: bool,
) {
    const LANGUAGES: [(&str, &str); 17] = [
        ("", "Auto-detect"),
        ("en", "English"),
        ("es", "Spanish"),
        ("fr", "French"),
        ("de", "German"),
        ("pt", "Portuguese"),
        ("ar", "Arabic"),
        ("hi", "Hindi"),
        ("zh", "Chinese"),
        ("ja", "Japanese"),
        ("ko", "Korean"),
        ("ru", "Russian"),
        ("it", "Italian"),
        ("nl", "Dutch"),
        ("pl", "Polish"),
        ("tr", "Turkish"),
        ("uk", "Ukrainian"),
    ];
    let row_h = 20.0;
    let menu_h = LANGUAGES.len() as f32 * row_h + 12.0;
    let menu_w = 224.0;
    st.hits.push(0.0, 0.0, win_w, win_h, SetHit::CloseSttLangDropdown);
    canvas.fill_round_rect(
        x + 2.0,
        y + 4.0,
        menu_w,
        menu_h,
        radius::CARD,
        Rgba::BLACK.with_alpha(0.28),
    );
    canvas.fill_round_rect(x, y, menu_w, menu_h, radius::CARD, palette::SURFACE.resolve(dark));
    canvas.stroke_round_rect(
        x,
        y,
        menu_w,
        menu_h,
        radius::CARD,
        palette::HAIRLINE_STRONG.resolve(dark),
        1.0,
    );
    st.hits.push(x, y, menu_w, menu_h, SetHit::CloseSttLangDropdown);
    for (i, (code, label)) in LANGUAGES.iter().enumerate() {
        let ry = y + 6.0 + i as f32 * row_h;
        let selected = st.settings.stt_language == *code;
        if selected {
            canvas.fill_round_rect(
                x + 5.0,
                ry,
                menu_w - 10.0,
                row_h,
                radius::FIELD,
                palette::CANOPY_SOFT.resolve(dark),
            );
        }
        canvas.draw_text(
            label,
            x + 12.0,
            ry,
            menu_w - 24.0,
            row_h,
            TypeStyle::Caption,
            if selected {
                palette::CANOPY.resolve(dark)
            } else {
                palette::INK.resolve(dark)
            },
            AlignH::Left,
            AlignV::Center,
            false,
        );
        st.hits
            .push(x + 5.0, ry, menu_w - 10.0, row_h, SetHit::SelectSttLang((*code).into()));
    }
}

fn stt_language_label(code: &str) -> &'static str {
    match code {
        "" => "Auto-detect",
        "en" => "English",
        "es" => "Spanish",
        "fr" => "French",
        "de" => "German",
        "pt" => "Portuguese",
        "ar" => "Arabic",
        "hi" => "Hindi",
        "zh" => "Chinese",
        "ja" => "Japanese",
        "ko" => "Korean",
        "ru" => "Russian",
        "it" => "Italian",
        "nl" => "Dutch",
        "pl" => "Polish",
        "tr" => "Turkish",
        "uk" => "Ukrainian",
        _ => "Custom",
    }
}

fn is_local_speech_model(spec: &str) -> bool {
    matches!(
        spec,
        "parakeet:v3" | "canary:180m-flash" | "whisper:small" | "whisper:turbo"
    )
}

fn microphone_label(selected: Option<u32>, devices: &[super::audio_win::MicrophoneDevice]) -> String {
    match selected {
        None => "System default".into(),
        Some(id) => devices
            .iter()
            .find(|device| device.id == id)
            .map(|device| device.name.clone())
            .unwrap_or_else(|| "Disconnected — system default active".into()),
    }
}

fn pointer_tolerance_label(setting: &str) -> &'static str {
    match setting {
        "sensitive" => "Sensitive — 2 moves stop",
        "assistive" => "Assistive — deliberate 48 px move",
        _ => "Standard — 3 moves stop",
    }
}

fn header(canvas: &Canvas, x: f32, y: &mut f32, text: &str, dark: bool) {
    canvas.draw_text(
        text,
        x,
        *y,
        480.0,
        26.0,
        TypeStyle::Title,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    *y += 38.0;
}

fn row_switch(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    title: &str,
    sub: &str,
    on: bool,
    dark: bool,
    hits: &mut HitList<SetHit>,
    act: SetHit,
) {
    canvas.fill_round_rect(x, y, w, 54.0, radius::CARD, palette::SURFACE_SUNKEN.resolve(dark));
    canvas.draw_text(
        title,
        x + 16.0,
        y + 9.0,
        w - 76.0,
        18.0,
        TypeStyle::Label,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    canvas.draw_text(
        sub,
        x + 16.0,
        y + 29.0,
        w - 76.0,
        16.0,
        TypeStyle::Caption,
        palette::INK2.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    let sw = paint_canopy_switch(canvas, x + w - 48.0, y + 17.0, on, dark);
    hits.push(sw[0], sw[1], sw[2], sw[3], act);
}

fn row_button(
    canvas: &Canvas,
    x: f32,
    y: f32,
    w: f32,
    title: &str,
    value: &str,
    hovered: bool,
    dark: bool,
    hits: &mut HitList<SetHit>,
    act: SetHit,
) {
    let fill = if hovered {
        palette::CANOPY_SOFT.resolve(dark)
    } else {
        palette::SURFACE_SUNKEN.resolve(dark)
    };
    canvas.fill_round_rect(x, y, w, 42.0, radius::CARD, fill);
    canvas.draw_text(
        title,
        x + 16.0,
        y,
        w / 2.0,
        42.0,
        TypeStyle::Label,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );
    canvas.draw_text(
        value,
        x + w / 2.0,
        y,
        w / 2.0 - 16.0,
        42.0,
        TypeStyle::Callout,
        palette::CANOPY.resolve(dark),
        AlignH::Right,
        AlignV::Center,
        false,
    );
    hits.push(x, y, w, 42.0, act);
}

fn filtered_dropdown_models(st: &SettingsUi) -> Vec<DiscoveredModel> {
    let Some(ref cat) = st.catalog else {
        return Vec::new();
    };
    cat.models
        .iter()
        .filter(|m| match st.model_role_filter {
            ModelRoleFilter::All => true,
            ModelRoleFilter::Brain => m.role == "brain",
            ModelRoleFilter::Stt => m.role == "stt",
            ModelRoleFilter::Live => m.role == "live",
        })
        .cloned()
        .collect()
}

fn format_ctx(ctx: u64) -> String {
    if ctx >= 1_000_000 {
        format!("{}M", ctx / 1_000_000)
    } else if ctx >= 1_000 {
        format!("{}k", ctx / 1_000)
    } else {
        String::new()
    }
}

fn paint_model_dropdown(
    canvas: &Canvas,
    st: &mut SettingsUi,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    vendor: &str,
    win_w: f32,
    win_h: f32,
    dark: bool,
) {
    // Backdrop hit region so clicks outside dropdown close it cleanly
    st.hits.push(0.0, 0.0, win_w, win_h, SetHit::CloseModelDropdown);
    canvas.fill_round_rect(
        x + 2.0,
        y + 6.0,
        w,
        h,
        radius::CARD + 2.0,
        Rgba::BLACK.with_alpha(if dark { 0.45 } else { 0.16 }),
    );
    canvas.fill_round_rect(x, y, w, h, radius::CARD + 2.0, palette::SURFACE.resolve(dark));
    canvas.stroke_round_rect(
        x,
        y,
        w,
        h,
        radius::CARD + 2.0,
        palette::HAIRLINE_STRONG.resolve(dark),
        1.0,
    );
    st.hits.push(x, y, w, h, SetHit::DropdownBg);

    let filtered = filtered_dropdown_models(st);
    let title = if st.model_loading {
        format!("Fetching live models from {vendor}…")
    } else if let Some(ref cat) = st.catalog {
        if cat.ok {
            format!("{vendor} · {} shown", filtered.len())
        } else {
            format!("{vendor} · Could not load")
        }
    } else {
        format!("{vendor} · Live Models")
    };
    canvas.draw_text(
        &title,
        x + 16.0,
        y + 10.0,
        w - 220.0,
        24.0,
        TypeStyle::Headline,
        palette::INK.resolve(dark),
        AlignH::Left,
        AlignV::Center,
        false,
    );

    // Free only toggle + Refresh + Close (x)
    let close_x = x + w - 34.0;
    let refresh_x = close_x - 68.0;
    let free_x = refresh_x - 94.0;
    paint_pill_chip(
        canvas,
        free_x,
        y + 10.0,
        88.0,
        24.0,
        if st.model_free_only { "Free only" } else { "All prices" },
        st.model_free_only,
        st.hovered == Some(SetHit::ToggleFreeOnly),
        st.model_free_only.then(|| palette::LANDED.resolve(dark)),
        dark,
    );
    st.hits.push(free_x, y + 10.0, 88.0, 24.0, SetHit::ToggleFreeOnly);

    paint_secondary_button(
        canvas,
        refresh_x,
        y + 10.0,
        62.0,
        24.0,
        "Refresh",
        st.hovered == Some(SetHit::RefreshModels),
        dark,
    );
    st.hits.push(refresh_x, y + 10.0, 62.0, 24.0, SetHit::RefreshModels);

    if st.hovered == Some(SetHit::CloseModelDropdown) {
        canvas.fill_circle(
            close_x + 12.0,
            y + 22.0,
            11.0,
            palette::INK.resolve(dark).with_alpha(0.08),
        );
    }
    paint_close_icon(canvas, close_x + 12.0, y + 22.0, 4.2, palette::INK2.resolve(dark));
    st.hits.push(close_x, y + 10.0, 24.0, 24.0, SetHit::CloseModelDropdown);

    // Role filter segmented track ("All" | "Screen (Brain)" | "Voice (STT)" | "Live")
    let roles = [
        (ModelRoleFilter::All, "All Work"),
        (ModelRoleFilter::Brain, "Screen (Brain)"),
        (ModelRoleFilter::Stt, "Voice (STT)"),
        (ModelRoleFilter::Live, "Live Voice"),
    ];
    let r_idx = roles.iter().position(|(r, _)| *r == st.model_role_filter);
    paint_segmented_track(
        canvas,
        x + 16.0,
        y + 42.0,
        w - 32.0,
        28.0,
        &["All Work", "Screen (Brain)", "Voice (STT)", "Live Voice"],
        r_idx,
        dark,
        &mut st.hits,
        |idx| SetHit::SetModelRoleFilter(roles[idx].0),
    );

    let list_y = y + 78.0;
    let list_h = h - 98.0;
    let row_h = 38.0;
    let vis_rows = (list_h / row_h).floor().max(1.0) as usize;
    let max_scroll = filtered.len().saturating_sub(vis_rows);
    if st.dropdown_scroll > max_scroll {
        st.dropdown_scroll = max_scroll;
    }

    if st.model_loading {
        canvas.draw_text(
            "Querying /models with your saved key…",
            x + 16.0,
            list_y + 12.0,
            w - 32.0,
            24.0,
            TypeStyle::Callout,
            palette::INK2.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
    } else if filtered.is_empty() {
        let empty_msg = st
            .catalog
            .as_ref()
            .filter(|c| !c.ok)
            .map(|c| {
                if !c.error.is_empty() {
                    c.error.as_str()
                } else if !c.note.is_empty() {
                    c.note.as_str()
                } else {
                    "Failed to query /models endpoint."
                }
            })
            .unwrap_or("No matching models found for this filter.");
        canvas.draw_text(
            empty_msg,
            x + 16.0,
            list_y + 12.0,
            w - 32.0,
            44.0,
            TypeStyle::Callout,
            palette::INK2.resolve(dark),
            AlignH::Left,
            AlignV::Top,
            true,
        );
    } else {
        for (i, m) in filtered.iter().skip(st.dropdown_scroll).take(vis_rows).enumerate() {
            let ry = list_y + i as f32 * row_h;
            let hit = SetHit::PickDiscoveredModel(m.spec.clone(), m.role.clone(), m.work.clone());
            let is_cur =
                st.settings.provider == m.spec || st.settings.stt == m.spec || st.settings.live_provider == m.spec;
            let is_hov = st.hovered.as_ref() == Some(&hit);
            if is_cur {
                canvas.fill_round_rect(
                    x + 12.0,
                    ry + 2.0,
                    w - 24.0,
                    row_h - 4.0,
                    7.0,
                    palette::CANOPY_SOFT.resolve(dark),
                );
            } else if is_hov {
                canvas.fill_round_rect(
                    x + 12.0,
                    ry + 2.0,
                    w - 24.0,
                    row_h - 4.0,
                    7.0,
                    palette::SURFACE_SUNKEN.resolve(dark),
                );
            }

            let ctx_s = format_ctx(m.context);
            let sub = if ctx_s.is_empty() {
                m.id.clone()
            } else {
                format!("{} · {ctx_s}", m.id)
            };
            canvas.draw_text(
                &m.label,
                x + 22.0,
                ry + 3.0,
                w - 224.0,
                16.0,
                TypeStyle::Label,
                palette::INK.resolve(dark),
                AlignH::Left,
                AlignV::Center,
                false,
            );
            canvas.draw_text(
                &sub,
                x + 22.0,
                ry + 19.0,
                w - 224.0,
                16.0,
                TypeStyle::Caption,
                palette::INK3.resolve(dark),
                AlignH::Left,
                AlignV::Center,
                false,
            );

            // Work pill (Screen / Voice STT / Live / Text)
            let (w_bg, w_fg) = match m.role.as_str() {
                "brain" => (palette::CANOPY_SOFT.resolve(dark), palette::CANOPY.resolve(dark)),
                "stt" => (palette::SKY.resolve(dark).with_alpha(0.14), palette::SKY.resolve(dark)),
                "live" => (
                    palette::HOLD.resolve(dark).with_alpha(0.16),
                    palette::HOLD.resolve(dark),
                ),
                _ => (palette::SURFACE_SUNKEN.resolve(dark), palette::INK2.resolve(dark)),
            };
            let work_x = x + w - 196.0;
            canvas.fill_round_rect(work_x, ry + 8.0, 102.0, 22.0, 6.0, w_bg);
            canvas.draw_text(
                &m.work,
                work_x + 4.0,
                ry + 8.0,
                94.0,
                22.0,
                TypeStyle::Caption,
                w_fg,
                AlignH::Center,
                AlignV::Center,
                false,
            );

            // Free / Paid pill
            let (p_bg, p_fg) = if m.free {
                (
                    palette::LANDED.resolve(dark).with_alpha(0.14),
                    palette::LANDED.resolve(dark),
                )
            } else {
                (palette::SURFACE_SUNKEN.resolve(dark), palette::INK3.resolve(dark))
            };
            let price_x = x + w - 88.0;
            canvas.fill_round_rect(price_x, ry + 8.0, 72.0, 22.0, 6.0, p_bg);
            canvas.draw_text(
                &m.price_tag,
                price_x + 4.0,
                ry + 8.0,
                64.0,
                22.0,
                TypeStyle::Caption,
                p_fg,
                AlignH::Center,
                AlignV::Center,
                false,
            );

            st.hits.push(x + 12.0, ry + 2.0, w - 24.0, row_h - 4.0, hit);
        }
    }

    if let Some(ref cat) = st.catalog
        && cat.ok
        && !cat.note.is_empty()
    {
        canvas.draw_text(
            &cat.note,
            x + 16.0,
            y + h - 18.0,
            w - 32.0,
            14.0,
            TypeStyle::Caption,
            palette::INK3.resolve(dark),
            AlignH::Left,
            AlignV::Center,
            false,
        );
    }
}

fn target_vendor_for_key_ops(st: &SettingsUi) -> Result<String, String> {
    if st.selected_vendor != CUSTOM_VENDOR_ID {
        return Ok(st.selected_vendor.clone());
    }
    let raw_env = read_edit_string(st.custom_env_edit).to_ascii_uppercase();
    if !is_valid_env_name(&raw_env) {
        return Err("Enter a valid uppercase env var name (e.g. GROQ_API_KEY).".into());
    }
    Ok(format!("{CUSTOM_ENV_PREFIX}{raw_env}"))
}

extern "system" fn settings_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            SET.with(|c| {
                if let Some(ref st) = *c.borrow() {
                    sync_child_controls(st);
                }
            });
            LRESULT(0)
        }
        WM_CTLCOLOREDIT => {
            let hdc = HDC(wparam.0 as *mut _);
            SET.with(|c| {
                let b = c.borrow();
                let Some(ref st) = *b else {
                    return LRESULT(0);
                };
                let dark = resolve_dark(st.settings.theme_mode());
                let ink = palette::INK.resolve(dark);
                let bg = palette::SURFACE_SUNKEN.resolve(dark);
                unsafe {
                    let _ = SetTextColor(hdc, rgba_to_colorref(ink));
                    let _ = SetBkColor(hdc, rgba_to_colorref(bg));
                }
                let brush = if dark { st.brush_dark } else { st.brush_light };
                LRESULT(brush.0 as isize)
            })
        }
        WM_MOUSEMOVE => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let ch = SET.with(|c| {
                if let Some(ref mut s) = *c.borrow_mut() {
                    let h = s.hits.hit(x, y);
                    if h != s.hovered {
                        s.hovered = h;
                        return true;
                    }
                }
                false
            });
            if ch {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_MOUSEWHEEL => {
            let delta = ((wparam.0 >> 16) & 0xFFFF) as i16;
            let changed = SET.with(|c| {
                let mut b = c.borrow_mut();
                if let Some(ref mut s) = *b
                    && s.tab == SettingsTab::BrainKeys
                    && s.dropdown_open
                {
                    let len = filtered_dropdown_models(s).len();
                    if delta < 0 {
                        s.dropdown_scroll = (s.dropdown_scroll + 1).min(len.saturating_sub(1));
                    } else {
                        s.dropdown_scroll = s.dropdown_scroll.saturating_sub(1);
                    }
                    return true;
                }
                false
            });
            if changed {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_KEYDOWN => {
            let vk = wparam.0 as u32;
            let (handled, resync_dd, notify_cb) = SET.with(|c| {
                let mut b = c.borrow_mut();
                let Some(ref mut s) = *b else {
                    return (false, false, None);
                };
                if vk == 0x1B && s.dropdown_open {
                    s.dropdown_open = false;
                    return (true, true, None);
                }
                if !s.recorder.recording_open && !s.recorder.recording_talk && !s.recorder.recording_stop {
                    return (false, false, None);
                }
                if vk == 0x1B {
                    s.recorder.recording_open = false;
                    s.recorder.recording_talk = false;
                    s.recorder.recording_stop = false;
                    return (true, false, None);
                }
                let ctrl =
                    unsafe { (windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x11) & (1 << 15) as i16) != 0 };
                let shift =
                    unsafe { (windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x10) & (1 << 15) as i16) != 0 };
                let alt =
                    unsafe { (windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState(0x12) & (1 << 15) as i16) != 0 };
                if let Some(spec) = ShortcutRecorder::key_from_vk(ctrl, shift, alt, vk) {
                    let conflict = if s.recorder.recording_open {
                        spec == s.settings.talk_hotkey || spec == s.settings.stop_hotkey
                    } else if s.recorder.recording_talk {
                        spec == s.settings.open_hotkey || spec == s.settings.stop_hotkey
                    } else {
                        spec == s.settings.open_hotkey || spec == s.settings.talk_hotkey
                    };
                    if conflict {
                        s.recorder.error = Some("That shortcut is already assigned to another Freefall action.".into());
                        return (true, false, None);
                    }
                    s.recorder.error = None;
                    if s.recorder.recording_open {
                        s.settings.open_hotkey = spec;
                    } else if s.recorder.recording_talk {
                        s.settings.talk_hotkey = spec;
                    } else {
                        s.settings.stop_hotkey = spec;
                    }
                    s.recorder.recording_open = false;
                    s.recorder.recording_talk = false;
                    s.recorder.recording_stop = false;
                    let snap = s.settings.clone();
                    let cb = s.cb.take();
                    return (true, false, cb.map(|c| (c, snap)));
                }
                (false, false, None)
            });
            if resync_dd {
                SET.with(|c| {
                    if let Some(ref st) = *c.borrow() {
                        sync_child_controls(st);
                    }
                });
            }
            if let Some((mut cbs, snap)) = notify_cb {
                (cbs.on_changed)(snap);
                SET.with(|c| {
                    if let Some(ref mut s) = *c.borrow_mut() {
                        s.cb = Some(cbs);
                    }
                });
            }
            if handled {
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let x = (lparam.0 & 0xFFFF) as i16 as f32;
            let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as f32;
            let hit = SET.with(|c| c.borrow().as_ref().and_then(|s| s.hits.hit(x, y)));
            if let Some(h) = hit {
                let (resync, theme_dark, consent_needed, clear_memory, run_onboarding, taken_cb, snap, update_action) = SET.with(|c| {
                    let mut b = c.borrow_mut();
                    let Some(ref mut s) = *b else {
                        return (false, None, false, false, false, None, None, None);
                    };
                    let mut notify = true;
                    let mut resync = false;
                    let mut consent_needed = false;
                    let mut clear_memory = false;
                    let mut run_onboarding = false;
                    let mut update_action = None;
                    match h.clone() {
                        SetHit::Tab(t) => {
                            s.tab = t;
                            s.dropdown_open = false;
                            if t == SettingsTab::VoiceShortcuts {
                                refresh_voice_statuses_async(s.hwnd);
                            } else if t == SettingsTab::NotesUpdates && s.notes_request == 0 {
                                s.notes_msg = "Loading notes…".into();
                                s.notes_request = start_notes_request(s.hwnd, NotesAction::List);
                            } else if t == SettingsTab::BrainKeys {
                                let uv = url_vendor_for_ui(&s.settings.provider, &s.selected_vendor);
                                if s.catalog.as_ref().is_none_or(|c| c.vendor != uv) {
                                    s.model_loading = true;
                                    fetch_models_async(s.hwnd, uv, read_edit_string(s.url_edit), s.model_free_only, false);
                                }
                            }
                            resync = true;
                            notify = false;
                        }
                        SetHit::CycleTheme => {
                            s.settings.theme = match s.settings.theme.as_str() {
                                "system" => "light".into(),
                                "light" => "dark".into(),
                                _ => "system".into(),
                            };
                            let tm = s.settings.theme_mode();
                            set_active_theme_mode(tm);
                        }
                        SetHit::ToggleAutoStart => s.settings.auto_start_brain = !s.settings.auto_start_brain,
                        SetHit::ToggleLaunchAtLogin => {
                            let desired = !s.settings.launch_at_login;
                            match super::login_item::set(desired) {
                                Ok(()) => {
                                    s.settings.launch_at_login = desired;
                                    s.login_note = if desired { "Freefall will open when this account signs in." } else { "Freefall will not open at sign-in." }.into();
                                }
                                Err(e) => {
                                    s.login_note = e;
                                    notify = false;
                                }
                            }
                        }
                        SetHit::ToggleMemory => s.settings.memory_enabled = !s.settings.memory_enabled,
                        SetHit::ClearMemory => {
                            clear_memory = true;
                            notify = false;
                        }
                        SetHit::RunOnboarding => {
                            run_onboarding = true;
                            notify = false;
                        }
                        SetHit::SetActionPace(pace) => {
                            s.settings.speed_settle = match pace.as_str() {
                                "careful" => 0.0,
                                "fast" => 1.0,
                                _ => 0.5,
                            };
                        }
                        SetHit::CyclePointerTolerance => {
                            s.settings.pointer_tolerance = match s.settings.pointer_tolerance.as_str() {
                                "sensitive" => "standard",
                                "standard" => "assistive",
                                _ => "sensitive",
                            }.into();
                        }
                        SetHit::CycleMicrophone => {
                            let devices = super::audio_win::microphones();
                            let mut choices = Vec::with_capacity(devices.len() + 1);
                            choices.push(None);
                            choices.extend(devices.iter().map(|d| Some(d.id)));
                            let current = choices.iter().position(|id| *id == s.settings.microphone_device).unwrap_or(0);
                            s.settings.microphone_device = choices[(current + 1) % choices.len()];
                        }
                        SetHit::ToggleConfirmRisky => s.settings.confirm_risky = !s.settings.confirm_risky,
                        SetHit::CycleCountdown => {
                            s.settings.countdown_s = match s.settings.countdown_s {
                                15 => 30,
                                30 => 60,
                                _ => 15,
                            };
                        }
                        SetHit::ToggleDriveConsent => {
                            if !s.settings.drive_consent {
                                consent_needed = true;
                                notify = false;
                            } else {
                                s.settings.drive_consent = false;
                            }
                        }
                        SetHit::SelectPreset(spec) => {
                            s.settings.provider = spec.clone();
                            s.selected_vendor = vendor_for_provider(&spec);
                            let ks = KeyStore::default_store();
                            let cur_stt_v = split_provider_spec(&s.settings.stt).0;
                            let cur_stt_missing_key = matches!(cur_stt_v, "groq" | "openai" | "gemini" | "deepgram" | "deepseek") && !ks.has(cur_stt_v);
                            let synced = if cur_stt_missing_key {
                                match s.selected_vendor.as_str() {
                                    "gemini" => Some("gemini:gemini-2.5-flash"),
                                    "groq" => Some("groq:whisper-large-v3-turbo"),
                                    "openai" => Some("openai:gpt-4o-mini-transcribe"),
                                    "deepseek" => Some("deepseek:asr"),
                                    _ => None,
                                }
                            } else {
                                None
                            };
                            if let Some(new_stt) = synced {
                                s.settings.stt = new_stt.into();
                                populate_voice_fields(s);
                                s.brain_note = format!("Selected {spec} (STT synced to {new_stt})");
                            } else {
                                s.brain_note = format!("Selected {spec}");
                            }
                            populate_brain_fields(s);
                            let uv = url_vendor_for_ui(&s.settings.provider, &s.selected_vendor);
                            if s.catalog.as_ref().is_none_or(|c| c.vendor != uv) {
                                s.model_loading = true;
                                s.dropdown_scroll = 0;
                                fetch_models_async(s.hwnd, uv, read_edit_string(s.url_edit), s.model_free_only, false);
                            }
                            resync = true;
                        }
                        SetHit::ToggleModelDropdown => {
                            if s.dropdown_open {
                                s.dropdown_open = false;
                            } else {
                                let uv = url_vendor_for_ui(&s.settings.provider, &s.selected_vendor);
                                s.dropdown_open = true;
                                s.dropdown_scroll = 0;
                                if s.catalog.as_ref().is_none_or(|c| !c.ok || c.vendor != uv) {
                                    s.model_loading = true;
                                    fetch_models_async(s.hwnd, uv, read_edit_string(s.url_edit), s.model_free_only, true);
                                }
                            }
                            resync = true;
                            notify = false;
                        }
                        SetHit::CloseModelDropdown => {
                            s.dropdown_open = false;
                            resync = true;
                            notify = false;
                        }
                        SetHit::DropdownBg => {
                            notify = false;
                        }
                        SetHit::RefreshModels => {
                            let uv = url_vendor_for_ui(&s.settings.provider, &s.selected_vendor);
                            s.model_loading = true;
                            s.dropdown_scroll = 0;
                            fetch_models_async(s.hwnd, uv, read_edit_string(s.url_edit), s.model_free_only, true);
                            notify = false;
                        }
                        SetHit::ToggleFreeOnly => {
                            s.model_free_only = !s.model_free_only;
                            s.model_loading = true;
                            s.dropdown_scroll = 0;
                            let uv = url_vendor_for_ui(&s.settings.provider, &s.selected_vendor);
                            fetch_models_async(s.hwnd, uv, read_edit_string(s.url_edit), s.model_free_only, true);
                            notify = false;
                        }
                        SetHit::SetModelRoleFilter(f) => {
                            s.model_role_filter = f;
                            s.dropdown_scroll = 0;
                            notify = false;
                        }
                        SetHit::PickDiscoveredModel(spec, role, work) => {
                            if role == "stt" {
                                s.settings.stt = spec.clone();
                                populate_voice_fields(s);
                                s.brain_note = format!("Voice STT set to {spec} ({work})");
                            } else if role == "live" {
                                s.settings.live_provider = spec.clone();
                                s.brain_note = format!("Live Voice set to {spec} ({work})");
                            } else {
                                s.settings.provider = spec.clone();
                                populate_brain_fields(s);
                                s.brain_note = format!("Selected {spec} ({work})");
                            }
                            s.dropdown_open = false;
                            resync = true;
                        }
                        SetHit::ApplyModelSpec => {
                            let raw = read_edit_string(s.model_edit);
                            match normalize_model_spec(&raw, &s.settings.provider, &s.selected_vendor) {
                                None => {
                                    s.brain_note = "Enter a model name (e.g. qwen/qwen3.6-max-preview:free) or vendor:model (e.g. openai-compatible:gpt-4o).".into();
                                    notify = false;
                                }
                                Some(spec) => {
                                    s.settings.provider = spec.clone();
                                    let v = vendor_for_provider(&spec);
                                    if s.selected_vendor != CUSTOM_VENDOR_ID || v == "openai-compatible" {
                                        s.selected_vendor = v;
                                    }
                                    populate_brain_fields(s);
                                    resync = true;
                                    s.brain_note = format!("Applied model spec: {spec}");
                                }
                            }
                        }
                        SetHit::SaveBaseUrl => {
                            let uv = url_vendor_for_ui(&s.settings.provider, &s.selected_vendor);
                            let raw = read_edit_string(s.url_edit);
                            match validate_base_url(&raw) {
                                Ok(clean) => {
                                    if clean.is_empty() {
                                        s.settings.base_urls.remove(&uv);
                                        s.brain_note = format!("Cleared custom Base URL for {uv} (using default).");
                                    } else {
                                        s.settings.base_urls.insert(uv.clone(), clean.clone());
                                        s.brain_note = format!("Saved {uv} Base URL: {clean}");
                                    }
                                    populate_brain_fields(s);
                                }
                                Err(e) => {
                                    s.brain_note = e;
                                    notify = false;
                                }
                            }
                        }
                        SetHit::ResetBaseUrl => {
                            let uv = url_vendor_for_ui(&s.settings.provider, &s.selected_vendor);
                            s.settings.base_urls.remove(&uv);
                            populate_brain_fields(s);
                            s.brain_note = format!("Reset {uv} Base URL to default.");
                        }
                        SetHit::ApplyBrainUrl => {
                            let burl = read_edit_string(s.brain_edit);
                            if burl.starts_with("ws://") || burl.starts_with("wss://") {
                                s.settings.brain_url = burl.clone();
                                s.brain_note = format!("Brain URL set to {burl}");
                            } else {
                                s.brain_note = "Brain URL must start with ws:// or wss://".into();
                                notify = false;
                            }
                        }
                        SetHit::SelectVendor(v) => {
                            s.selected_vendor = v;
                            populate_brain_fields(s);
                            resync = true;
                            notify = false;
                        }
                        SetHit::ToggleShowKey => {
                            s.show_key = !s.show_key;
                            let mask = if s.show_key { 0usize } else { 0x25CFusize };
                            unsafe {
                                let _ = SendMessageW(s.key_edit, EM_SETPASSWORDCHAR, Some(WPARAM(mask)), Some(LPARAM(0)));
                                let _ = InvalidateRect(Some(s.key_edit), None, true);
                            }
                            notify = false;
                        }
                        SetHit::SaveKey => {
                            match target_vendor_for_key_ops(s) {
                                Ok(target) => {
                                    let raw = read_edit_string(s.key_edit);
                                    let ks = KeyStore::default_store();
                                    match ks.set(&target, &raw) {
                                        Ok(()) => {
                                            set_edit_string(s.key_edit, "");
                                            let fetch_vendor = if target.starts_with(CUSTOM_ENV_PREFIX) {
                                                url_vendor_for_ui(&s.settings.provider, &s.selected_vendor)
                                            } else {
                                                target.clone()
                                            };
                                            s.key_note = format!("Saved {target} key — loading free models for {fetch_vendor}…");
                                            s.model_loading = true;
                                            s.model_free_only = true;
                                            s.model_role_filter = ModelRoleFilter::All;
                                            s.dropdown_scroll = 0;
                                            let b_url = s
                                                .settings
                                                .base_urls
                                                .get(&fetch_vendor)
                                                .filter(|u| !u.is_empty())
                                                .cloned()
                                                .unwrap_or_else(|| default_base_url(&fetch_vendor).to_string());
                                            fetch_models_async(s.hwnd, fetch_vendor, b_url, true, true);
                                        }
                                        Err(e) => {
                                            s.key_note = e;
                                            notify = false;
                                        }
                                    }
                                }
                                Err(e) => {
                                    s.key_note = e;
                                    notify = false;
                                }
                            }
                        }
                        SetHit::RemoveKey => {
                            match target_vendor_for_key_ops(s) {
                                Ok(target) => {
                                    let ks = KeyStore::default_store();
                                    let _ = ks.remove(&target);
                                    s.key_note = format!("Removed {target} key from DPAPI vault.");
                                }
                                Err(e) => {
                                    s.key_note = e;
                                    notify = false;
                                }
                            }
                        }
                        SetHit::SetCaptureScreen => s.settings.capture_mode = CaptureScopeMode::Screen,
                        SetHit::SetCapturePrivate => s.settings.capture_mode = CaptureScopeMode::App,
                        SetHit::CyclePrivateApp => {
                            let apps = list_shareable_apps();
                            if !apps.is_empty() {
                                let i = apps
                                    .iter()
                                    .position(|a| a.exe_name.eq_ignore_ascii_case(&s.settings.private_app))
                                    .map(|p| (p + 1) % apps.len())
                                    .unwrap_or(0);
                                s.settings.private_app = apps[i].exe_name.clone();
                            }
                        }
                        SetHit::ToggleShowBuddy => s.settings.show_buddy = !s.settings.show_buddy,
                        SetHit::ToggleFollowCursor => s.settings.follow_cursor = !s.settings.follow_cursor,
                        SetHit::ToggleDrawingOn => s.settings.drawing_on = !s.settings.drawing_on,
                        SetHit::ToggleDrawingsVisible => s.settings.drawings_visible = !s.settings.drawings_visible,
                        SetHit::ToggleSeeFreefall => s.settings.let_model_see_freefall = !s.settings.let_model_see_freefall,
                        SetHit::SetBuddySpeed(sp) => s.settings.cursor_speed = sp,
                        SetHit::ToggleVoiceOn => s.settings.voice_on = !s.settings.voice_on,
                        SetHit::SelectSttPreset(spec) => {
                            s.settings.stt = spec.clone();
                            populate_voice_fields(s);
                            s.speech_note = format!("STT set to {spec}");
                        }
                        SetHit::ApplySttSpec => {
                            let spec = read_edit_string(s.stt_edit);
                            if spec.is_empty() {
                                s.speech_note = "Enter an STT spec like groq:whisper-large-v3-turbo.".into();
                                notify = false;
                            } else {
                                s.settings.stt = spec.clone();
                                populate_voice_fields(s);
                                s.speech_note = format!("Applied STT: {spec}");
                            }
                        }
                        SetHit::ToggleSttLangDropdown => {
                            s.stt_language_dropdown_open = !s.stt_language_dropdown_open;
                            notify = false;
                        }
                        SetHit::CloseSttLangDropdown => {
                            s.stt_language_dropdown_open = false;
                            notify = false;
                        }
                        SetHit::SelectSttLang(lang) => {
                            s.settings.stt_language = lang.clone();
                            s.stt_language_dropdown_open = false;
                            s.speech_note = if lang.is_empty() {
                                "STT language: Auto-detect (English & Hindi)".into()
                            } else {
                                format!("STT language pinned to '{lang}'")
                            };
                        }
                        SetHit::OpenSttKey(vendor) => {
                            s.tab = SettingsTab::BrainKeys;
                            s.selected_vendor = vendor.clone();
                            populate_brain_fields(s);
                            s.key_note = format!("Paste your {} API key below and click Save Key.", vendor.to_ascii_uppercase());
                            resync = true;
                            notify = false;
                        }
                        SetHit::SelectTtsEngine(engine) => {
                            s.settings.tts_engine = engine.clone();
                            s.system_voice_page = 0;
                            match engine.as_str() {
                                "system" => {
                                    if !s.settings.tts_voice.is_empty()
                                        && !s.system_voices.iter().any(|(id, _)| id == &s.settings.tts_voice)
                                    {
                                        s.settings.tts_voice.clear();
                                    }
                                }
                                "openai" => {
                                    if !["alloy", "ash", "ballad", "coral", "echo", "sage", "shimmer", "verse", "marin", "cedar"]
                                        .contains(&s.settings.tts_voice.as_str())
                                    {
                                        s.settings.tts_voice = "alloy".into();
                                    }
                                }
                                _ => {
                                    if !s.settings.tts_voice.ends_with("Neural") {
                                        s.settings.tts_voice = "en-US-ChristopherNeural".into();
                                    }
                                }
                            }
                            populate_voice_fields(s);
                            resync = true;
                            s.speech_note = format!("Spoken reply engine: {engine}");
                        }
                        SetHit::SelectTtsVoice(voice) => {
                            s.settings.tts_voice = voice.clone();
                            if s.settings.tts_engine == "system" {
                                if let Some(index) = s.system_voices.iter().position(|(id, _)| id == &voice) {
                                    s.system_voice_page = index / 5;
                                }
                            }
                            populate_voice_fields(s);
                            s.speech_note = format!("Voice selected: {voice}");
                        }
                        SetHit::PreviousSystemVoicePage => {
                            s.system_voice_page = s.system_voice_page.saturating_sub(1);
                            notify = false;
                        }
                        SetHit::NextSystemVoicePage => {
                            let pages = s.system_voices.len().div_ceil(5);
                            s.system_voice_page = (s.system_voice_page + 1).min(pages.saturating_sub(1));
                            notify = false;
                        }
                        SetHit::ApplyVoiceSpec => {
                            let voice = read_edit_string(s.voice_edit);
                            let valid = if s.settings.tts_engine == "system" {
                                voice.is_empty() || s.system_voices.iter().any(|(id, _)| id.eq_ignore_ascii_case(&voice))
                            } else if s.settings.tts_engine == "openai" {
                                voice.is_empty() || ["alloy", "ash", "ballad", "coral", "echo", "sage", "shimmer", "verse", "marin", "cedar"].contains(&voice.as_str())
                            } else {
                                !voice.is_empty()
                            };
                            if !valid {
                                s.speech_note = match s.settings.tts_engine.as_str() {
                                    "system" => "Choose an installed Windows voice or leave Voice blank for the Windows default.".into(),
                                    "openai" => "Use a Realtime voice: alloy, ash, ballad, coral, echo, sage, shimmer, verse, marin or cedar.".into(),
                                    _ => "Enter an Edge neural voice name (e.g. hi-IN-MadhurNeural).".into(),
                                };
                                notify = false;
                            } else {
                                s.settings.tts_voice = voice.clone();
                                if s.settings.tts_engine == "system" {
                                    if let Some(index) = s.system_voices.iter().position(|(id, _)| id.eq_ignore_ascii_case(&voice)) {
                                        s.system_voice_page = index / 5;
                                    }
                                }
                                populate_voice_fields(s);
                                s.speech_note = if voice.is_empty() { "Using the Windows default voice.".into() } else { format!("Saved voice: {voice}") };
                            }
                        }
                        SetHit::SetTtsRate(rate) => {
                            s.settings.tts_rate = rate.clone();
                            s.speech_note = format!("Speech speed: {rate}");
                        }
                        SetHit::ApplyTtsServerUrl => {
                            let url = read_edit_string(s.tts_url_edit);
                            if url.starts_with("http://") || url.starts_with("https://") {
                                s.settings.tts_server_url = url.clone();
                                s.speech_note = format!("Local TTS server URL: {url}");
                            } else {
                                s.speech_note = "Server URL must start with http:// or https://".into();
                                notify = false;
                            }
                        }
                        SetHit::TestTtsVoice => {
                            let v_input = read_edit_string(s.voice_edit);
                            if !v_input.is_empty() {
                                s.settings.tts_voice = v_input;
                            }
                            let u_input = read_edit_string(s.tts_url_edit);
                            if u_input.starts_with("http://") || u_input.starts_with("https://") {
                                s.settings.tts_server_url = u_input;
                            }
                            let engine = s.settings.tts_engine.clone();
                            let voice = s.settings.tts_voice.clone();
                            let rate = s.settings.tts_rate.clone();
                            let url = s.settings.tts_server_url.clone();
                            let hwnd_raw = s.hwnd.0 as isize;
                            s.speech_note = format!("Speaking sample with {voice}…");
                            let sample = if voice.starts_with("hi-") {
                                "Namaste! Main Freefall hoon, aapki aawaz aur kaam dono ke liye taiyaar."
                            } else {
                                "Hello from Freefall! Whisper transcription and Edge neural voices are active."
                            };
                            test_speak(sample, &engine, &voice, &rate, &url, move |res| {
                                let msg = match res {
                                    Ok(m) => m,
                                    Err(e) => format!("Voice test failed: {e}"),
                                };
                                post_tts_note(hwnd_raw, msg);
                            });
                        }
                        SetHit::SetupTts => {
                            let hwnd_raw = s.hwnd.0 as isize;
                            s.speech_note = "Checking voice engines…".into();
                            std::thread::spawn(move || {
                                let msg = match install_edge_tts() {
                                    Ok(m) => m,
                                    Err(e) => format!("Voice setup error: {e}"),
                                };
                                post_tts_note(hwnd_raw, msg);
                            });
                            notify = false;
                        }
                        SetHit::RecordOpenHotkey => {
                            s.recorder.recording_open = !s.recorder.recording_open;
                            s.recorder.recording_talk = false;
                            s.recorder.recording_stop = false;
                            s.recorder.error = None;
                            notify = false;
                        }
                        SetHit::RecordTalkHotkey => {
                            s.recorder.recording_talk = !s.recorder.recording_talk;
                            s.recorder.recording_open = false;
                            s.recorder.recording_stop = false;
                            s.recorder.error = None;
                            notify = false;
                        }
                        SetHit::RecordStopHotkey => {
                            s.recorder.recording_stop = !s.recorder.recording_stop;
                            s.recorder.recording_open = false;
                            s.recorder.recording_talk = false;
                            s.recorder.error = None;
                            notify = false;
                        }
                        SetHit::ResetHotkeys => {
                            s.settings.open_hotkey = "Ctrl+Shift+Space".into();
                            s.settings.talk_hotkey = "Ctrl+Space".into();
                            s.settings.stop_hotkey.clear();
                            s.recorder.recording_open = false;
                            s.recorder.recording_talk = false;
                            s.recorder.recording_stop = false;
                        }
                        SetHit::InstallSpeechModel(spec) => {
                            if let Some(py) = find_python_for_brain() {
                                let st_cur = speech_model_status(Some(&py));
                                let act = if st_cur.is_ready(&spec) { "remove" } else { "install" };
                                s.speech_note = match run_speech_model_action(&py, act, &spec) {
                                    Ok(m) => m,
                                    Err(e) => e,
                                };
                                s.speech_status = speech_model_status(Some(&py));
                            } else {
                                s.speech_note = format!("Python runtime not found; cannot manage {spec}.");
                            }
                            notify = false;
                        }
                        SetHit::AddAppNote => {
                            if s.notes_request == 0 {
                                let app = read_edit_string(s.note_app_edit);
                                let text = read_edit_string(s.note_text_edit);
                                s.notes_msg = "Saving note…".into();
                                s.notes_request = start_notes_request(s.hwnd, NotesAction::Add { app, text });
                            }
                            notify = false;
                        }
                        SetHit::RemoveAppNote(app) => {
                            if s.notes_request == 0 {
                                s.notes_msg = "Removing notes…".into();
                                s.notes_request = start_notes_request(s.hwnd, NotesAction::Remove { app });
                            }
                            notify = false;
                        }
                        SetHit::NotesPagePrevious => {
                            s.notes_page = s.notes_page.saturating_sub(1);
                            notify = false;
                        }
                        SetHit::NotesPageNext => {
                            s.notes_page = (s.notes_page + 1).min(s.notes_store.notes.len().div_ceil(6).saturating_sub(1));
                            notify = false;
                        }
                        SetHit::CheckUpdates => {
                            if !s.update_status.downloading {
                                if let Some(update) = s.update_status.verified.clone() {
                                    update_action = Some(UpdateAction::Install(update));
                                } else if s.update_status.update_available && s.update_status.installable {
                                    if let Some(version) = s.update_status.latest.clone() {
                                        update_action = Some(UpdateAction::Download {
                                            python: find_python_for_brain(),
                                            current: s.update_status.current.clone(),
                                            version,
                                        });
                                    }
                                } else {
                                    let py = find_python_for_brain();
                                    s.update_status = check_for_updates(py.as_deref());
                                }
                            }
                            notify = false;
                        }
                        SetHit::OpenReleases => {
                            let _ = std::process::Command::new("explorer.exe")
                                .arg(&s.update_status.release_url)
                                .spawn();
                            notify = false;
                        }
                        SetHit::RefreshClis => {
                            s.cli_summary = probe_agent_clis()
                                .into_iter()
                                .map(|a| {
                                    let status = match a.status {
                                        super::chatgpt_plan::AgentSignIn::SignedIn(_) => "signed in".to_string(),
                                        super::chatgpt_plan::AgentSignIn::NotSignedIn if a.name == "Antigravity" => "not signed in — run agy once to sign in".to_string(),
                                        super::chatgpt_plan::AgentSignIn::NotSignedIn => "not signed in".to_string(),
                                        super::chatgpt_plan::AgentSignIn::NotInstalled => "not installed".to_string(),
                                        super::chatgpt_plan::AgentSignIn::Unknown => "unknown".to_string(),
                                    };
                                    if a.name == "Antigravity" {
                                        format!("{}: {status} (detect only — not a model option)", a.name)
                                    } else {
                                        format!("{}: {status}", a.name)
                                    }
                                })
                                .collect();
                            notify = false;
                        }
                        SetHit::UseChatGptPlan => {
                            s.settings.provider = "chatgpt:gpt-5.4".into();
                            populate_brain_fields(s);
                            s.brain_note = "Switched to ChatGPT Plan (uses local Codex CLI).".into();
                        }
                    }
                    let theme_dark = if matches!(h, SetHit::CycleTheme) {
                        Some(resolve_dark(s.settings.theme_mode()))
                    } else {
                        None
                    };
                    let taken_cb = if notify || consent_needed || clear_memory || run_onboarding { s.cb.take() } else { None };
                    let snap = if notify { Some(s.settings.clone()) } else { None };
                    (resync, theme_dark, consent_needed, clear_memory, run_onboarding, taken_cb, snap, update_action)
                });
                if resync {
                    SET.with(|c| {
                        if let Some(ref s) = *c.borrow() {
                            sync_child_controls(s);
                        }
                    });
                }
                if let Some(dark) = theme_dark {
                    style_window_frame(hwnd, dark);
                }
                if let Some(mut cbs) = taken_cb {
                    if consent_needed {
                        (cbs.on_request_drive_consent)();
                    } else if clear_memory {
                        let result = (cbs.on_clear_memory)();
                        SET.with(|c| {
                            if let Some(ref mut s) = *c.borrow_mut() {
                                s.memory_note = match result {
                                    Ok(()) => "Memory cleared on this PC.".into(),
                                    Err(e) => format!("Memory could not be cleared: {e}"),
                                };
                            }
                        });
                    } else if run_onboarding {
                        (cbs.on_run_onboarding)();
                    } else if let Some(s) = snap {
                        (cbs.on_changed)(s);
                    }
                    SET.with(|c| {
                        if let Some(ref mut s) = *c.borrow_mut() {
                            s.cb = Some(cbs);
                        }
                    });
                }
                if let Some(action) = update_action {
                    run_update_action(hwnd, action);
                }
                unsafe {
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_NOTES_DONE => {
            let request = wparam.0;
            let result = PENDING_NOTES.lock().ok().and_then(|mut pending| {
                let index = pending.iter().position(|(id, _, _)| *id == request)?;
                Some(pending.swap_remove(index))
            });
            if let Some((_, action, result)) = result {
                SET.with(|cell| {
                    if let Some(ref mut st) = *cell.borrow_mut() && st.notes_request == request {
                        st.notes_request = 0;
                        match result {
                            Ok(answer) if answer.ok => {
                                st.notes_msg = match &action {
                                    NotesAction::List if !answer.enabled => "App notes are disabled in the brain configuration.".into(),
                                    NotesAction::List => String::new(),
                                    NotesAction::Add { app, .. } => format!("Saved note for {}.", answer.app.as_deref().unwrap_or(app)),
                                    NotesAction::Remove { app } => format!("Removed notes for {}.", answer.app.as_deref().unwrap_or(app)),
                                };
                                if matches!(action, NotesAction::Add { .. }) {
                                    set_edit_string(st.note_app_edit, "");
                                    set_edit_string(st.note_text_edit, "");
                                }
                                st.notes_store = answer;
                                st.notes_loaded = true;
                            }
                            Ok(answer) => st.notes_msg = answer.error.unwrap_or_else(|| "The brain refused the notes request.".into()),
                            Err(error) => st.notes_msg = error,
                        }
                    }
                });
            }
            unsafe { let _ = InvalidateRect(Some(hwnd), None, false); }
            LRESULT(0)
        }
        WM_TTS_ASYNC_DONE => {
            SET.with(|c| {
                if let Some(ref mut st) = *c.borrow_mut()
                    && let Ok(mut g) = PENDING_TTS_NOTE.lock()
                    && let Some(msg) = g.take()
                {
                    st.speech_note = msg;
                }
            });
            refresh_voice_statuses_async(hwnd);
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_VOICE_STATUS_DONE => {
            SET.with(|c| {
                if let Some(ref mut st) = *c.borrow_mut()
                    && let Ok(mut g) = PENDING_VOICE_STATUS.lock()
                    && let Some((ts, ss, voices)) = g.take()
                {
                    st.tts_status = ts;
                    st.speech_status = ss;
                    st.system_voices = voices;
                }
            });
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MODELS_DONE => {
            let need_resync = SET.with(|c| {
                if let Some(ref mut st) = *c.borrow_mut()
                    && let Ok(mut g) = PENDING_MODELS.lock()
                    && let Some((auto_open, cat)) = g.take()
                {
                    st.model_loading = false;
                    st.dropdown_scroll = 0;
                    if !cat.note.is_empty() {
                        st.brain_note = cat.note.clone();
                    }
                    let should_open = auto_open && cat.ok && !cat.models.is_empty();
                    st.catalog = Some(cat);
                    if should_open {
                        st.dropdown_open = true;
                        return true;
                    }
                }
                false
            });
            if need_resync {
                SET.with(|c| {
                    if let Some(ref st) = *c.borrow() {
                        sync_child_controls(st);
                    }
                });
            }
            unsafe {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_UPDATE_DONE => {
            apply_pending_update();
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            unsafe {
                let hdc = BeginPaint(hwnd, &mut ps);
                let mut rc = RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let w = (rc.right - rc.left).max(1);
                let h = (rc.bottom - rc.top).max(1);
                let _ = with_d2d(|ctx| {
                    let surf = LayeredSurface::new(ctx, w, h)?;
                    surf.paint_to_hdc(hdc, |canvas| paint_settings(canvas, w as f32, h as f32))
                });
                let _ = EndPaint(hwnd, &ps);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            SET.with(|c| {
                if let Some(s) = c.borrow_mut().take() {
                    if let Ok(mut pending) = PENDING_NOTES.lock() {
                        pending.retain(|(id, _, _)| *id != s.notes_request);
                    }
                    unsafe {
                        let _ = DeleteObject(s.edit_font.into());
                        let _ = DeleteObject(s.brush_light.into());
                        let _ = DeleteObject(s.brush_dark.into());
                    }
                }
            });
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}
