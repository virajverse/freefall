//! Signed GitHub release update checker (`freefall update check --json`).
//!
//! 1:1 port of `app/Sources/FreefallApp/UpdateController.swift`.

use std::fs::{self, OpenOptions};
use std::path::{Path, PathBuf};
use std::process::Command;

#[cfg(windows)]
use std::os::windows::{fs::OpenOptionsExt, process::CommandExt};

#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, HWND};
#[cfg(windows)]
use windows::Win32::Storage::FileSystem::FILE_SHARE_READ;
#[cfg(windows)]
use windows::Win32::System::ApplicationInstallationAndServicing::{
    INSTALLPROPERTY_INSTALLLOCATION, MsiEnumRelatedProductsW, MsiGetProductInfoW,
};
#[cfg(windows)]
use windows::Win32::UI::Shell::{SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
#[cfg(windows)]
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
#[cfg(windows)]
use windows::core::{PCWSTR, PWSTR, w};

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateStatus {
    pub current: String,
    pub latest: Option<String>,
    pub update_available: bool,
    pub installable: bool,
    pub downloading: bool,
    pub verified: Option<VerifiedUpdate>,
    pub release_url: String,
    pub note: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VerifiedUpdate {
    pub version: String,
    pub path: PathBuf,
    pub sha256: String,
    /// Exact Authenticode certificate subject, or its 40-character thumbprint.
    pub publisher: String,
}

impl Default for UpdateStatus {
    fn default() -> Self {
        Self {
            current: env!("CARGO_PKG_VERSION").to_string(),
            latest: None,
            update_available: false,
            installable: false,
            downloading: false,
            verified: None,
            release_url: "https://github.com/virajverse/freefall/releases".into(),
            note: "Windows update signing is not configured in this build. Use Releases for manual MSI updates.".into(),
        }
    }
}

pub fn check_for_updates(python_exe: Option<&Path>) -> UpdateStatus {
    let mut st = UpdateStatus::default();
    let Some(py) = python_exe else {
        st.note = "Open GitHub Releases to check for newer Windows MSI builds.".into();
        return st;
    };
    let mut cmd = Command::new(py);
    cmd.args([
        "-I",
        "-B",
        "-m",
        "freefall.cli",
        "update",
        "check",
        "--json",
        "--current",
        &st.current,
        "--platform",
        "windows-x64",
    ])
    .env_remove("FREEFALL_UPDATE_TEST_FEED")
    .env_remove("FREEFALL_UPDATE_TEST_KEYS");
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let out = cmd.output();
    match out {
        Ok(o) => {
            let Ok(v) = serde_json::from_slice::<serde_json::Value>(&o.stdout) else {
                st.note = "Could not read the signed update check response.".into();
                return st;
            };
            st.latest = v["version"].as_str().map(str::to_string);
            st.update_available = v["status"].as_str() == Some("available");
            let asset = &v["asset"];
            let asset_name = asset["name"].as_str().unwrap_or_default();
            let publisher = asset["publisher"].as_str().unwrap_or_default();
            st.installable = st.update_available
                && asset_name.to_ascii_lowercase().ends_with(".msi")
                && !publisher.trim().is_empty()
                && is_current_msi_install();
            if let Some(url) = v["releases_url"].as_str() {
                st.release_url = url.to_string();
            }
            st.note = match v["status"].as_str().unwrap_or("error") {
                "available" if st.installable => format!(
                    "Freefall {} is available. Download it to verify the signed MSI before installing.",
                    st.latest.as_deref().unwrap_or("update")
                ),
                "available"
                    if asset_name.to_ascii_lowercase().ends_with(".msi")
                        && !publisher.trim().is_empty() =>
                {
                    "A signed MSI is available. In-app installation works only from the MSI-installed copy; use Releases to update this build manually.".into()
                }
                "available" => {
                    "A newer release is available, but it has no signed Windows MSI. Use Releases to update manually."
                        .into()
                }
                "up_to_date" => format!("Freefall is up to date (v{}).", st.current),
                "no_key" => {
                    "This Windows build has no update verification key. Use Releases and install the MSI manually."
                        .into()
                }
                "no_build" => "No signed Windows update is published yet. Use Releases for manual MSI updates.".into(),
                _ => v["error"]
                    .as_str()
                    .or_else(|| v["message"].as_str())
                    .unwrap_or("Could not check GitHub releases right now.")
                    .to_string(),
            };
        }
        Err(_) => st.note = "Could not start the signed update check.".into(),
    }
    st
}

pub fn download_update(
    python_exe: Option<&Path>,
    current: &str,
    expected_version: &str,
) -> Result<VerifiedUpdate, String> {
    if !is_current_msi_install() {
        return Err("In-app MSI updates are available only from the MSI-installed Freefall app. Use GitHub Releases to update this build.".into());
    }
    let py = python_exe.ok_or("The bundled Python runtime is unavailable; cannot download a verified update.")?;
    let folder = updates_dir()?;
    fs::create_dir_all(&folder).map_err(|e| format!("Cannot create the update folder: {e}"))?;
    let mut cmd = Command::new(py);
    cmd.args([
        "-I",
        "-B",
        "-m",
        "freefall.cli",
        "update",
        "download",
        "--json",
        "--current",
        current,
        "--platform",
        "windows-x64",
        "--to",
    ])
    .arg(&folder)
    .env_remove("FREEFALL_UPDATE_TEST_FEED")
    .env_remove("FREEFALL_UPDATE_TEST_KEYS")
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::piped())
    .stderr(std::process::Stdio::piped());
    #[cfg(windows)]
    cmd.creation_flags(CREATE_NO_WINDOW);
    let output = cmd
        .output()
        .map_err(|e| format!("Could not start the signed update download: {e}"))?;
    let value: serde_json::Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "The update downloader returned unreadable data; no installer was opened.".to_string())?;
    if !output.status.success() || value["status"].as_str() != Some("downloaded") {
        return Err(value["error"]
            .as_str()
            .or_else(|| value["message"].as_str())
            .unwrap_or("The signed Windows update could not be downloaded.")
            .to_string());
    }
    let version = value["version"].as_str().unwrap_or_default();
    if version != expected_version {
        return Err("The verified download version changed; check for updates again.".into());
    }
    let asset = &value["asset"];
    let name = asset["name"].as_str().unwrap_or_default();
    let digest = asset["sha256"].as_str().unwrap_or_default();
    let publisher = asset["publisher"].as_str().unwrap_or_default().trim();
    if !name.to_ascii_lowercase().ends_with(".msi")
        || digest.len() != 64
        || !digest.bytes().all(|b| b.is_ascii_hexdigit())
        || publisher.is_empty()
    {
        return Err("The signed manifest has no usable MSI, SHA-256, or Windows publisher.".into());
    }
    let returned_path = PathBuf::from(value["path"].as_str().unwrap_or_default());
    let root = folder
        .canonicalize()
        .map_err(|e| format!("Cannot verify the update folder: {e}"))?;
    let path = returned_path
        .canonicalize()
        .map_err(|e| format!("The verified installer is missing: {e}"))?;
    if path.parent() != Some(root.as_path())
        || path.file_name().and_then(|s| s.to_str()) != Some(name)
        || !path.is_file()
        || path.metadata().map(|m| m.len()).unwrap_or(0) == 0
    {
        return Err("The downloaded MSI path did not match the signed manifest.".into());
    }
    Ok(VerifiedUpdate {
        version: version.to_string(),
        path,
        sha256: digest.to_ascii_lowercase(),
        publisher: publisher.to_string(),
    })
}

pub fn install_update(update: &VerifiedUpdate, owner: HWND) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;

        if !is_current_msi_install() {
            return Err("In-app MSI updates are available only from the MSI-installed Freefall app. Use GitHub Releases to update this build.".into());
        }

        let root = updates_dir()?
            .canonicalize()
            .map_err(|e| format!("Cannot verify the update folder: {e}"))?;
        let path = update
            .path
            .canonicalize()
            .map_err(|e| format!("The verified installer is missing: {e}"))?;
        if path.parent() != Some(root.as_path()) || !path.is_file() {
            return Err("The installer is no longer in Freefall's verified update folder.".into());
        }

        // Keep the verified file open without write/delete sharing through
        // signature verification and installer launch, preventing replacement
        // between the final hash check and msiexec opening the package.
        let _locked_file = OpenOptions::new()
            .read(true)
            .share_mode(FILE_SHARE_READ.0)
            .open(&path)
            .map_err(|e| format!("Cannot lock the verified installer: {e}"))?;
        verify_authenticode(&path, &update.publisher, &update.sha256)?;

        let root = std::env::var_os("SystemRoot").ok_or("Windows system folder is unavailable.")?;
        let msiexec = PathBuf::from(root).join("System32").join("msiexec.exe");
        if !msiexec.is_file() {
            return Err("Windows Installer (msiexec.exe) was not found.".into());
        }
        let params = format!("/i \"{}\" /passive /norestart", path.display());
        let msiexec_w: Vec<u16> = msiexec.as_os_str().encode_wide().chain(Some(0)).collect();
        let params_w: Vec<u16> = params.encode_utf16().chain(Some(0)).collect();
        let mut info = SHELLEXECUTEINFOW {
            cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
            fMask: SEE_MASK_NOCLOSEPROCESS,
            hwnd: owner,
            lpVerb: w!("runas"),
            lpFile: PCWSTR(msiexec_w.as_ptr()),
            lpParameters: PCWSTR(params_w.as_ptr()),
            nShow: SW_SHOWNORMAL.0,
            ..Default::default()
        };
        unsafe { ShellExecuteExW(&mut info) }.map_err(|e| {
            if e.code().0 as u32 == 0x8007_04C7 {
                "Administrator approval was cancelled; Freefall is still running.".into()
            } else {
                format!("Could not start the Windows installer: {e}")
            }
        })?;
        if !info.hProcess.is_invalid() {
            unsafe {
                let _ = CloseHandle(info.hProcess);
            }
        } else {
            return Err("Windows did not return an installer process; Freefall is still running.".into());
        }
        Ok(())
    }
    #[cfg(not(windows))]
    {
        let _ = (update, owner);
        Err("Windows MSI installation is available only on Windows.".into())
    }
}

/// Bind an in-app MSI update to the exact copy Windows Installer registered.
/// This keeps portable and development builds from installing a separate
/// Program Files copy and then claiming they updated themselves.
#[cfg(windows)]
fn is_current_msi_install() -> bool {
    const UPGRADE_CODE: &str = "{8CE23E8A-4ACA-422D-93C7-FC73103F1D20}";
    const ERROR_SUCCESS: u32 = 0;
    const ERROR_NO_MORE_ITEMS: u32 = 259;

    let Ok(exe) = std::env::current_exe().and_then(|p| p.canonicalize()) else {
        return false;
    };
    let upgrade_code: Vec<u16> = UPGRADE_CODE.encode_utf16().chain(Some(0)).collect();
    for index in 0..1024 {
        let mut product_code = [0u16; 39]; // ProductCode GUID, including its terminator.
        let result = unsafe {
            MsiEnumRelatedProductsW(
                PCWSTR(upgrade_code.as_ptr()),
                None,
                index,
                PWSTR(product_code.as_mut_ptr()),
            )
        };
        if result == ERROR_NO_MORE_ITEMS {
            break;
        }
        if result != ERROR_SUCCESS {
            return false;
        }

        let mut location = vec![0u16; 32768];
        let mut chars = (location.len() - 1) as u32;
        let result = unsafe {
            MsiGetProductInfoW(
                PCWSTR(product_code.as_ptr()),
                INSTALLPROPERTY_INSTALLLOCATION,
                Some(PWSTR(location.as_mut_ptr())),
                Some(&mut chars),
            )
        };
        if result != ERROR_SUCCESS {
            continue;
        }
        let end = location.iter().position(|c| *c == 0).unwrap_or(location.len());
        if end == 0 {
            continue;
        }
        let root = PathBuf::from(String::from_utf16_lossy(&location[..end]));
        let Ok(expected) = root.join("bin").join("freefall-ui.exe").canonicalize() else {
            continue;
        };
        if exe
            .as_os_str()
            .to_string_lossy()
            .eq_ignore_ascii_case(&expected.as_os_str().to_string_lossy())
        {
            return true;
        }
    }
    false
}

#[cfg(not(windows))]
fn is_current_msi_install() -> bool {
    false
}

#[cfg(windows)]
fn verify_authenticode(path: &Path, publisher: &str, sha256: &str) -> Result<(), String> {
    let system_root = std::env::var_os("SystemRoot").ok_or("Windows system folder is unavailable.")?;
    let powershell = PathBuf::from(system_root)
        .join("System32")
        .join("WindowsPowerShell")
        .join("v1.0")
        .join("powershell.exe");
    if !powershell.is_file() {
        return Err("Windows PowerShell is unavailable for MSI signature verification.".into());
    }
    let quote_ps = |s: &str| format!("'{}'", s.replace('\'', "''"));
    let script = format!(
        "$ErrorActionPreference='Stop'; $p={}; $expected={}; $want={}; \
         $sig=Get-AuthenticodeSignature -LiteralPath $p; \
         if ($sig.Status -ne 'Valid' -or $null -eq $sig.SignerCertificate) {{ exit 2 }}; \
         if ($expected -match '^[0-9A-Fa-f ]{{40}}$') {{ \
           if (($sig.SignerCertificate.Thumbprint -replace '\\s','') -ine ($expected -replace '\\s','')) {{ exit 3 }} \
         }} elseif ($sig.SignerCertificate.Subject -ine $expected) {{ exit 3 }}; \
         $actual=(Get-FileHash -LiteralPath $p -Algorithm SHA256).Hash.ToLowerInvariant(); \
         if ($actual -ne $want) {{ exit 4 }}; exit 0",
        quote_ps(&path.to_string_lossy()),
        quote_ps(publisher),
        quote_ps(sha256),
    );
    let mut cmd = Command::new(powershell);
    cmd.args([
        "-NoProfile",
        "-NonInteractive",
        "-WindowStyle",
        "Hidden",
        "-Command",
        &script,
    ])
    .stdin(std::process::Stdio::null())
    .stdout(std::process::Stdio::null())
    .stderr(std::process::Stdio::null());
    cmd.creation_flags(CREATE_NO_WINDOW);
    match cmd.status() {
        Ok(status) if status.success() => Ok(()),
        Ok(_) => {
            Err("The MSI's Authenticode signature, publisher, or SHA-256 did not match the signed release.".into())
        }
        Err(_) => Err("Could not run Windows MSI signature verification.".into()),
    }
}

fn updates_dir() -> Result<PathBuf, String> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("Windows local app-data folder is unavailable.")?;
    Ok(PathBuf::from(local).join("Freefall").join("Updates"))
}
