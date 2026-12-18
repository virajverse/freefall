//! Per-user Windows sign-in launch registration.

use std::path::PathBuf;
use windows::Win32::System::Registry::{
    HKEY, HKEY_CURRENT_USER, KEY_QUERY_VALUE, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_SZ,
    RegCloseKey, RegCreateKeyExW, RegDeleteValueW, RegGetValueW, RegSetValueExW,
};
use windows::core::{PCWSTR, w};

const RUN_KEY: PCWSTR = w!(r"Software\Microsoft\Windows\CurrentVersion\Run");
const VALUE_NAME: PCWSTR = w!("Freefall");

pub fn is_enabled() -> bool {
    let mut size = 0u32;
    let first = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            None,
            Some(&mut size),
        )
    };
    if first.is_err() || size < 4 || size > 32 * 1024 {
        return false;
    }
    let mut value = vec![0u16; (size as usize).div_ceil(2)];
    let mut actual = size;
    let read_ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            VALUE_NAME,
            RRF_RT_REG_SZ,
            None,
            Some(value.as_mut_ptr().cast()),
            Some(&mut actual),
        )
    }
    .is_ok();
    if !read_ok {
        return false;
    }
    let end = value.iter().position(|&c| c == 0).unwrap_or(value.len());
    let configured = String::from_utf16_lossy(&value[..end]);
    let configured = configured.trim().trim_matches('"');
    if configured.is_empty() {
        return false;
    }
    let Ok(current) = std::env::current_exe() else {
        return false;
    };
    let configured = PathBuf::from(configured);
    let registered = configured.canonicalize().unwrap_or(configured);
    let current = current.canonicalize().unwrap_or(current);
    registered
        .to_string_lossy()
        .eq_ignore_ascii_case(&current.to_string_lossy())
}

pub fn set(enabled: bool) -> Result<(), String> {
    let command = if enabled {
        let exe = std::env::current_exe().map_err(|e| format!("Could not locate Freefall.exe: {e}"))?;
        Some(format!("\"{}\"", exe.display()))
    } else {
        None
    };
    let mut key = HKEY::default();
    let create = unsafe {
        RegCreateKeyExW(
            HKEY_CURRENT_USER,
            RUN_KEY,
            None,
            PCWSTR::null(),
            REG_OPTION_NON_VOLATILE,
            KEY_QUERY_VALUE | KEY_SET_VALUE,
            None,
            &mut key,
            None,
        )
    };
    if create.is_err() {
        return Err(format!(
            "Could not open this account's Windows sign-in settings ({create:?})."
        ));
    }

    let result = if let Some(command) = command {
        let mut wide: Vec<u16> = command.encode_utf16().collect();
        wide.push(0);
        let bytes = unsafe { std::slice::from_raw_parts(wide.as_ptr().cast::<u8>(), wide.len() * size_of::<u16>()) };
        unsafe { RegSetValueExW(key, VALUE_NAME, None, REG_SZ, Some(bytes)) }
    } else {
        unsafe { RegDeleteValueW(key, VALUE_NAME) }
    };
    let _ = unsafe { RegCloseKey(key) };
    if result.is_err() {
        return Err(format!(
            "Could not update this account's Windows sign-in setting ({result:?})."
        ));
    }

    if is_enabled() != enabled {
        return Err("Windows did not confirm the Freefall sign-in setting.".into());
    }
    Ok(())
}
