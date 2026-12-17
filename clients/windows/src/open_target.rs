//! Windows app, folder, and validated URL opener (`open "Name"`).
//!
//! Matches macOS `OpenTarget.swift` + `Executor.swift` semantics:
//! - Refuses `Guide` mode before inspecting or launching anything.
//! - Validates `http://`, `https://`, and `mailto:` links; refuses unsafe schemes (`file:`, `javascript:`, etc.).
//! - Resolves spoken home folders (`Downloads`, `Desktop`, ...) and existing directories cleanly.
//! - Finds running windows or installed Windows apps (App Paths registry, PATH, Program Files, Start Menu `.lnk`).
//! - Respects `Private` single-app mode (`off_target_app`) and `Dry-run` (`via: "dry-run"`).

use std::path::{Path, PathBuf};

/// Known spoken Windows user-folder aliases relative to `%USERPROFILE%`.
pub const KNOWN_FOLDERS: &[(&str, &str)] = &[
    ("home", ""),
    ("home folder", ""),
    ("desktop", "Desktop"),
    ("documents", "Documents"),
    ("downloads", "Downloads"),
    ("pictures", "Pictures"),
    ("music", "Music"),
    ("videos", "Videos"),
];

/// Friendly app names mapped to candidate Windows executable filenames.
const APP_ALIASES: &[(&str, &[&str])] = &[
    ("chrome", &["chrome.exe"]),
    ("google chrome", &["chrome.exe"]),
    ("edge", &["msedge.exe"]),
    ("microsoft edge", &["msedge.exe"]),
    ("firefox", &["firefox.exe"]),
    ("mozilla firefox", &["firefox.exe"]),
    ("brave", &["brave.exe"]),
    ("notepad", &["notepad.exe"]),
    ("calculator", &["calc.exe"]),
    ("calc", &["calc.exe"]),
    ("paint", &["mspaint.exe"]),
    ("mspaint", &["mspaint.exe"]),
    ("explorer", &["explorer.exe"]),
    ("file explorer", &["explorer.exe"]),
    ("cmd", &["cmd.exe"]),
    ("command prompt", &["cmd.exe"]),
    ("powershell", &["powershell.exe", "pwsh.exe"]),
    ("terminal", &["wt.exe", "WindowsTerminal.exe"]),
    ("windows terminal", &["wt.exe", "WindowsTerminal.exe"]),
    ("vscode", &["Code.exe", "code.exe"]),
    ("vs code", &["Code.exe", "code.exe"]),
    ("visual studio code", &["Code.exe", "code.exe"]),
    ("word", &["WINWORD.EXE"]),
    ("microsoft word", &["WINWORD.EXE"]),
    ("excel", &["EXCEL.EXE"]),
    ("microsoft excel", &["EXCEL.EXE"]),
    ("powerpoint", &["POWERPNT.EXE"]),
    ("outlook", &["olk.exe", "OUTLOOK.EXE"]),
    ("spotify", &["Spotify.exe"]),
    ("discord", &["Discord.exe"]),
    ("slack", &["slack.exe"]),
    ("whatsapp", &["WhatsApp.exe"]),
    ("telegram", &["Telegram.exe"]),
    ("task manager", &["Taskmgr.exe"]),
    ("settings", &["ms-settings:"]),
];

const BROWSER_NAMES: &[&str] = &["chrome", "msedge", "firefox", "brave", "opera", "vivaldi", "arc"];

/// Validate `http://`, `https://`, or `mailto:` URLs just like macOS `OpenTarget.linkURL`.
/// Returns `Ok(None)` when `name` has no URL scheme prefix.
pub fn validate_link_url(name: &str) -> Result<Option<String>, &'static str> {
    let text = name.trim();
    let Some(colon) = text.find(':') else {
        return Ok(None);
    };
    let prefix = &text[..colon];
    if prefix.is_empty()
        || !prefix.chars().next().is_some_and(|c| c.is_ascii_alphabetic())
        || !prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
    {
        return Ok(None);
    }
    // Single-letter Windows drive paths like `C:\Users` are folder paths, not URL schemes.
    if prefix.len() == 1 && text.as_bytes().get(colon + 1).is_some_and(|b| *b == b'\\' || *b == b'/') {
        return Ok(None);
    }
    let scheme = prefix.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https" | "mailto") {
        return Err("open_scheme_refused");
    }
    if text.len() > 200 || text.contains('\\') || text.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Err("open_invalid_url");
    }
    let rest = &text[colon + 1..];
    if scheme == "mailto" {
        let (addr, query) = rest.split_once('?').unwrap_or((rest, ""));
        if addr.contains('#') {
            return Err("open_invalid_url");
        }
        let Some((local, domain)) = addr.split_once('@') else {
            return Err("open_invalid_url");
        };
        if local.is_empty()
            || domain.is_empty()
            || !domain.contains('.')
            || local.chars().any(|c| "/:,;?&%".contains(c))
            || !domain.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
        {
            return Err("open_invalid_url");
        }
        if !query.is_empty() {
            for pair in query.split('&') {
                let Some((k, _)) = pair.split_once('=') else {
                    return Err("open_invalid_url");
                };
                let kl = k.to_ascii_lowercase();
                if kl != "subject" && kl != "body" {
                    return Err("open_invalid_url");
                }
            }
        }
        return Ok(Some(text.to_string()));
    }
    // http / https
    let Some(after_slashes) = rest.strip_prefix("//") else {
        return Err("open_invalid_url");
    };
    let authority = after_slashes.split(['/', '?', '#']).next().unwrap_or("");
    if authority.is_empty() || authority.contains('@') {
        return Err("open_invalid_url");
    }
    let (host, port_opt) = if let Some(h) = authority.strip_prefix('[') {
        let Some((v6, rem)) = h.split_once(']') else {
            return Err("open_invalid_url");
        };
        if let Some(p) = rem.strip_prefix(':') {
            (v6, Some(p))
        } else if rem.is_empty() {
            (v6, None)
        } else {
            return Err("open_invalid_url");
        }
    } else if let Some((h, p)) = authority.rsplit_once(':') {
        (h, Some(p))
    } else {
        (authority, None)
    };
    if host.is_empty() || host.contains('%') {
        return Err("open_invalid_url");
    }
    if let Some(port_str) = port_opt {
        let Ok(port) = port_str.parse::<u16>() else {
            return Err("open_invalid_url");
        };
        if port == 0 {
            return Err("open_invalid_url");
        }
    }
    Ok(Some(text.to_string()))
}

/// Resolve a spoken folder name or explicit directory path cleanly.
pub fn resolve_known_folder<F>(name: &str, home: &Path, is_dir: F) -> Option<PathBuf>
where
    F: Fn(&Path) -> bool,
{
    let n = name.trim();
    if n.is_empty() || n.contains('\0') {
        return None;
    }
    let low = n.to_ascii_lowercase();
    for (alias, sub) in KNOWN_FOLDERS {
        if low == *alias {
            let p = if sub.is_empty() { home.to_path_buf() } else { home.join(sub) };
            if is_dir(&p) {
                return Some(p);
            }
        }
    }
    if n == "~" {
        return is_dir(home).then(|| home.to_path_buf());
    }
    if let Some(rest) = n.strip_prefix("~/").or_else(|| n.strip_prefix("~\\")) {
        let p = home.join(rest);
        return is_dir(&p).then_some(p);
    }
    let looks_path = n.contains('\\') || n.contains('/') || (n.len() >= 2 && n.as_bytes()[1] == b':');
    if looks_path {
        let p = PathBuf::from(n);
        return is_dir(&p).then_some(p);
    }
    None
}

/// Return candidate executable filenames for a requested app name.
pub fn candidate_exes(name: &str) -> Vec<String> {
    let trimmed = name.trim();
    let low = trimmed.to_ascii_lowercase();
    let mut out = Vec::new();
    for (alias, exes) in APP_ALIASES {
        if low == *alias {
            for e in *exes {
                out.push((*e).to_string());
            }
        }
    }
    if !trimmed.is_empty() && !trimmed.contains(['\\', '/']) {
        if low.ends_with(".exe") {
            if !out.iter().any(|x| x.eq_ignore_ascii_case(trimmed)) {
                out.push(trimmed.to_string());
            }
        } else {
            let with_exe = format!("{trimmed}.exe");
            if !out.iter().any(|x| x.eq_ignore_ascii_case(&with_exe)) {
                out.push(with_exe);
            }
            let compact = low.replace(' ', "");
            if compact != low {
                let c_exe = format!("{compact}.exe");
                if !out.iter().any(|x| x.eq_ignore_ascii_case(&c_exe)) {
                    out.push(c_exe);
                }
            }
        }
    }
    out
}

pub fn normalize_app_stem(s: &str) -> String {
    let file = Path::new(s.trim())
        .file_name()
        .and_then(|x| x.to_str())
        .unwrap_or(s.trim());
    file.trim()
        .to_ascii_lowercase()
        .trim_end_matches(".exe")
        .to_string()
}

/// Whether `candidate` matches the locked target app in Private mode.
pub fn is_target_app(target_app: &str, candidate: &str) -> bool {
    let t = normalize_app_stem(target_app);
    let c = normalize_app_stem(candidate);
    if t == c {
        return true;
    }
    for exe in candidate_exes(target_app) {
        if normalize_app_stem(&exe) == c {
            return true;
        }
    }
    for exe in candidate_exes(candidate) {
        if normalize_app_stem(&exe) == t {
            return true;
        }
    }
    false
}

pub fn is_browser_name(app: &str) -> bool {
    let stem = normalize_app_stem(app);
    BROWSER_NAMES.contains(&stem.as_str())
}

#[cfg(windows)]
pub mod runtime {
    use super::*;
    use freefall_client_core::privacy::CaptureScope;
    use freefall_protocol::Mode;
    use serde_json::{Value, json};
    use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM};
    use windows::Win32::System::Registry::{HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, RRF_RT_REG_SZ, RegGetValueW};
    use windows::Win32::System::Threading::{
        OpenProcess, PROCESS_NAME_FORMAT, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
    };
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, IsWindowVisible,
        SW_RESTORE, SW_SHOWNOACTIVATE, SW_SHOWNORMAL, SetForegroundWindow, ShowWindow,
    };
    use windows::core::{BOOL, PCWSTR, PWSTR};

    struct RunningWin {
        hwnd: isize,
        exe_name: String,
        title: String,
    }

    fn list_running_windows() -> Vec<RunningWin> {
        unsafe extern "system" fn cb(hwnd: HWND, lp: LPARAM) -> BOOL {
            if !unsafe { IsWindowVisible(hwnd).as_bool() } {
                return BOOL(1);
            }
            let mut pid: u32 = 0;
            unsafe {
                GetWindowThreadProcessId(hwnd, Some(&mut pid));
            }
            if pid == 0 {
                return BOOL(1);
            }
            let mut title_buf = [0u16; 256];
            let tlen = unsafe { GetWindowTextW(hwnd, &mut title_buf) };
            let title = if tlen > 0 {
                String::from_utf16_lossy(&title_buf[..tlen as usize])
            } else {
                String::new()
            };
            let exe_name = unsafe {
                if let Ok(h) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid) {
                    let mut pbuf = [0u16; 512];
                    let mut sz = pbuf.len() as u32;
                    let ok = QueryFullProcessImageNameW(
                        h,
                        PROCESS_NAME_FORMAT(0),
                        PWSTR(pbuf.as_mut_ptr()),
                        &mut sz,
                    )
                    .is_ok();
                    let _ = CloseHandle(h);
                    if ok && sz > 0 {
                        let full = String::from_utf16_lossy(&pbuf[..sz as usize]);
                        Path::new(&full)
                            .file_name()
                            .and_then(|s| s.to_str())
                            .unwrap_or("")
                            .to_string()
                    } else {
                        String::new()
                    }
                } else {
                    String::new()
                }
            };
            if !exe_name.is_empty() {
                let out = unsafe { &mut *(lp.0 as *mut Vec<RunningWin>) };
                out.push(RunningWin {
                    hwnd: hwnd.0 as isize,
                    exe_name,
                    title,
                });
            }
            BOOL(1)
        }
        let mut out = Vec::<RunningWin>::new();
        unsafe {
            let _ = EnumWindows(Some(cb), LPARAM(&mut out as *mut _ as isize));
        }
        out
    }

    fn to_wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn reg_app_path(root: HKEY, exe_name: &str) -> Option<PathBuf> {
        let subkey = to_wide(&format!(
            r"SOFTWARE\Microsoft\Windows\CurrentVersion\App Paths\{exe_name}"
        ));
        let mut buf = [0u16; 1024];
        let mut bytes = (buf.len() * 2) as u32;
        let status = unsafe {
            RegGetValueW(
                root,
                PCWSTR(subkey.as_ptr()),
                PCWSTR::null(),
                RRF_RT_REG_SZ,
                None,
                Some(buf.as_mut_ptr() as *mut _),
                Some(&mut bytes),
            )
        };
        if status.0 != 0 || bytes < 2 {
            return None;
        }
        let len = (bytes as usize / 2).saturating_sub(1);
        let raw = String::from_utf16_lossy(&buf[..len]);
        let clean = raw.trim().trim_matches('"');
        let p = PathBuf::from(clean);
        p.is_file().then_some(p)
    }

    fn search_common_app_dirs(exe_name: &str) -> Option<PathBuf> {
        let mut roots = Vec::new();
        for env_key in ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"] {
            if let Ok(v) = std::env::var(env_key) {
                let p = PathBuf::from(v);
                if p.is_dir() {
                    roots.push(p.clone());
                    let progs = p.join("Programs");
                    if progs.is_dir() {
                        roots.push(progs);
                    }
                }
            }
        }
        if let Ok(windir) = std::env::var("SystemRoot") {
            let sys32 = PathBuf::from(&windir).join("System32");
            let direct = sys32.join(exe_name);
            if direct.is_file() {
                return Some(direct);
            }
            let win_direct = PathBuf::from(&windir).join(exe_name);
            if win_direct.is_file() {
                return Some(win_direct);
            }
        }
        if let Ok(path_var) = std::env::var("PATH") {
            for dir in std::env::split_paths(&path_var) {
                let cand = dir.join(exe_name);
                if cand.is_file() {
                    return Some(cand);
                }
            }
        }
        // Scan one or two levels deep in standard Program Files / LocalAppData\Programs
        for root in roots {
            let top = root.join(exe_name);
            if top.is_file() {
                return Some(top);
            }
            if let Ok(entries) = std::fs::read_dir(&root) {
                for entry in entries.flatten() {
                    let dir = entry.path();
                    if !dir.is_dir() {
                        continue;
                    }
                    let c1 = dir.join(exe_name);
                    if c1.is_file() {
                        return Some(c1);
                    }
                    for sub in ["Application", "bin"] {
                        let c2 = dir.join(sub).join(exe_name);
                        if c2.is_file() {
                            return Some(c2);
                        }
                    }
                }
            }
        }
        None
    }

    fn search_start_menu_lnk(name: &str) -> Option<PathBuf> {
        let want = name.trim().to_ascii_lowercase();
        if want.is_empty() {
            return None;
        }
        let mut dirs = Vec::new();
        if let Ok(pd) = std::env::var("ProgramData") {
            dirs.push(PathBuf::from(pd).join(r"Microsoft\Windows\Start Menu\Programs"));
        }
        if let Ok(ad) = std::env::var("APPDATA") {
            dirs.push(PathBuf::from(ad).join(r"Microsoft\Windows\Start Menu\Programs"));
        }
        fn walk(dir: &Path, want: &str, depth: usize) -> Option<PathBuf> {
            if depth > 3 {
                return None;
            }
            let Ok(rd) = std::fs::read_dir(dir) else {
                return None;
            };
            let mut exact = None;
            let mut partial = None;
            for entry in rd.flatten() {
                let p = entry.path();
                if p.is_dir() {
                    if let Some(hit) = walk(&p, want, depth + 1) {
                        return Some(hit);
                    }
                } else if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("lnk")) {
                    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_ascii_lowercase();
                    if stem == want {
                        exact = Some(p);
                        break;
                    } else if stem.contains(want) && partial.is_none() {
                        partial = Some(p);
                    }
                }
            }
            exact.or(partial)
        }
        for d in dirs {
            if let Some(hit) = walk(&d, &want, 0) {
                return Some(hit);
            }
        }
        None
    }

    fn shell_open(target: &str, activate: bool) -> Result<(), String> {
        let verb = to_wide("open");
        let file = to_wide(target);
        let show = if activate { SW_SHOWNORMAL } else { SW_SHOWNOACTIVATE };
        let res = unsafe {
            ShellExecuteW(
                None,
                PCWSTR(verb.as_ptr()),
                PCWSTR(file.as_ptr()),
                PCWSTR::null(),
                PCWSTR::null(),
                show,
            )
        };
        if (res.0 as isize) <= 32 {
            return Err("open_failed".into());
        }
        Ok(())
    }

    enum ResolvedWin {
        Folder(PathBuf),
        Running(RunningWin),
        Binary { path: String, stem: String },
    }

    pub fn execute_open(name: &str, mode: Mode, scope: &CaptureScope) -> Result<Value, String> {
        if mode == Mode::Guide {
            return Err("guide_mode: Guide never acts".into());
        }
        let target_app = match scope {
            CaptureScope::Private { name, .. } => Some(name.as_str()),
            CaptureScope::FullScreen { .. } => None,
        };

        // 1. Validate URL if it carries a scheme prefix
        if let Some(url) = validate_link_url(name)? {
            let is_draft = url.to_ascii_lowercase().starts_with("mailto:");
            if let Some(ta) = target_app
                && (is_draft || !is_browser_name(ta))
            {
                return Err("off_target_app".into());
            }
            if mode == Mode::DryRun {
                return Ok(json!({ "via": "dry-run", "planned": ["open"] }));
            }
            shell_open(&url, mode == Mode::Drive)?;
            return Ok(json!({
                "via": "workspace",
                "open": if is_draft { "draft" } else { "url" }
            }));
        }

        // 2. Folder resolution
        let home = std::env::var("USERPROFILE")
            .or_else(|_| std::env::var("HOME"))
            .map(PathBuf::from)
            .unwrap_or_else(|_| PathBuf::from("."));
        let resolved: ResolvedWin = if let Some(dir) = resolve_known_folder(name, &home, |p| p.is_dir()) {
            ResolvedWin::Folder(dir)
        } else {
            // 3. Running window or installed Windows app
            let candidates = candidate_exes(name);
            let windows = list_running_windows();
            let running_hit = windows.into_iter().find(|w| {
                candidates
                    .iter()
                    .any(|c| normalize_app_stem(c) == normalize_app_stem(&w.exe_name))
                    || normalize_app_stem(name) == normalize_app_stem(&w.exe_name)
                    || (!w.title.is_empty() && w.title.eq_ignore_ascii_case(name.trim()))
            });
            if let Some(win) = running_hit {
                ResolvedWin::Running(win)
            } else {
                let mut found: Option<(String, String)> = None;
                for cand in &candidates {
                    if cand == "ms-settings:" {
                        found = Some((cand.clone(), "settings".into()));
                        break;
                    }
                    if let Some(p) = reg_app_path(HKEY_CURRENT_USER, cand)
                        .or_else(|| reg_app_path(HKEY_LOCAL_MACHINE, cand))
                        .or_else(|| search_common_app_dirs(cand))
                    {
                        found = Some((p.to_string_lossy().to_string(), normalize_app_stem(cand)));
                        break;
                    }
                }
                if found.is_none()
                    && let Some(lnk) = search_start_menu_lnk(name)
                {
                    let stem = lnk.file_stem().and_then(|s| s.to_str()).unwrap_or(name).to_string();
                    found = Some((lnk.to_string_lossy().to_string(), stem));
                }
                let Some((path, stem)) = found else {
                    return Err("open_not_found".into());
                };
                ResolvedWin::Binary { path, stem }
            }
        };

        // Private single-app scope gate
        match &resolved {
            ResolvedWin::Folder(_) => {
                if target_app.is_some() {
                    return Err("off_target_app".into());
                }
            }
            ResolvedWin::Running(win) => {
                if let Some(ta) = target_app
                    && !is_target_app(ta, &win.exe_name)
                {
                    return Err("off_target_app".into());
                }
            }
            ResolvedWin::Binary { stem, path } => {
                if let Some(ta) = target_app
                    && !is_target_app(ta, stem)
                    && !is_target_app(ta, path)
                {
                    return Err("off_target_app".into());
                }
            }
        }

        if mode == Mode::DryRun {
            return Ok(json!({ "via": "dry-run", "planned": ["open"] }));
        }

        match resolved {
            ResolvedWin::Folder(dir) => {
                let s = dir.to_string_lossy().to_string();
                std::process::Command::new("explorer.exe")
                    .arg(&s)
                    .spawn()
                    .map_err(|_| "open_failed".to_string())?;
                Ok(json!({ "via": "workspace", "open": "folder" }))
            }
            ResolvedWin::Running(win) => {
                let app_name = normalize_app_stem(&win.exe_name);
                if mode == Mode::Drive {
                    let hwnd = HWND(win.hwnd as *mut _);
                    unsafe {
                        if IsIconic(hwnd).as_bool() {
                            let _ = ShowWindow(hwnd, SW_RESTORE);
                        } else {
                            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
                        }
                        let _ = SetForegroundWindow(hwnd);
                    }
                }
                Ok(json!({ "via": "workspace", "open": "app", "opened_app": app_name }))
            }
            ResolvedWin::Binary { path, stem } => {
                shell_open(&path, mode == Mode::Drive)?;
                if mode == Mode::Drive {
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                Ok(json!({ "via": "workspace", "open": "app", "opened_app": stem }))
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn url_validation_matches_security_rules() {
        assert_eq!(validate_link_url("chrome"), Ok(None));
        assert_eq!(validate_link_url(r"C:\Users\Admin"), Ok(None));
        assert_eq!(
            validate_link_url("https://example.com/path?a=1"),
            Ok(Some("https://example.com/path?a=1".into()))
        );
        assert_eq!(
            validate_link_url("mailto:user@example.com?subject=Hi"),
            Ok(Some("mailto:user@example.com?subject=Hi".into()))
        );
        assert_eq!(validate_link_url("file:///C:/Windows/win.ini"), Err("open_scheme_refused"));
        assert_eq!(validate_link_url("javascript:alert(1)"), Err("open_scheme_refused"));
        assert_eq!(validate_link_url("https://user:pass@example.com"), Err("open_invalid_url"));
        assert_eq!(validate_link_url("mailto:user@example.com?cc=x@y.com"), Err("open_invalid_url"));
    }

    #[test]
    fn folder_and_app_alias_resolution() {
        let home = PathBuf::from(r"C:\Users\Tester");
        let dir = resolve_known_folder("Downloads", &home, |p| p == home.join("Downloads"));
        assert_eq!(dir, Some(home.join("Downloads")));
        assert!(candidate_exes("chrome").iter().any(|x| x == "chrome.exe"));
        assert!(candidate_exes("vs code").iter().any(|x| x == "Code.exe"));
        assert!(is_target_app("Chrome", r"C:\Program Files\Google\Chrome\Application\chrome.exe"));
        assert!(!is_target_app("Notepad", "chrome.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn runtime_open_respects_guide_dry_run_and_private_scope() {
        use freefall_client_core::privacy::CaptureScope;
        use freefall_protocol::Mode;

        let scope = CaptureScope::FullScreen { display: 0 };
        let err = runtime::execute_open("notepad", Mode::Guide, &scope).unwrap_err();
        assert!(err.starts_with("guide_mode"), "unexpected error: {err}");

        let dry_url = runtime::execute_open("https://example.com", Mode::DryRun, &scope).unwrap();
        assert_eq!(dry_url["via"], "dry-run");

        let dry_app = runtime::execute_open("notepad", Mode::DryRun, &scope).unwrap();
        assert_eq!(dry_app["via"], "dry-run");

        let private_note = CaptureScope::Private {
            name: "notepad".into(),
            binding: freefall_client_core::privacy::TargetBinding { pid: 1, start_time: 1 },
            display: 0,
        };
        assert_eq!(
            runtime::execute_open("https://example.com", Mode::DryRun, &private_note).unwrap_err(),
            "off_target_app"
        );
    }
}
