//! Windows DPAPI encrypted API key store (`%APPDATA%\Freefall\keys.dpapi`)
//! and TOML brain configuration reader/writer (`~/.config/freefall/config.toml`).
//!
//! Uses `CryptProtectData` / `CryptUnprotectData` (current Windows user scope)
//! instead of macOS Keychain. Secrets never leave except into the brain
//! subprocess environment.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

pub const KEY_ENVS: &[(&str, &str, &str)] = &[
    ("openai", "OPENAI_API_KEY", "OpenAI"),
    ("anthropic", "ANTHROPIC_API_KEY", "Anthropic"),
    ("gemini", "GEMINI_API_KEY", "Google Gemini"),
    ("openrouter", "OPENROUTER_API_KEY", "OpenRouter"),
    ("groq", "GROQ_API_KEY", "Groq (LLM & Whisper)"),
    ("deepseek", "DEEPSEEK_API_KEY", "DeepSeek"),
    ("vercel", "AI_GATEWAY_API_KEY", "Vercel AI Gateway"),
    ("openai-compatible", "OPENAI_COMPATIBLE_API_KEY", "OpenAI-compatible"),
    ("deepgram", "DEEPGRAM_API_KEY", "Deepgram (voice)"),
];

pub const CUSTOM_ENV_PREFIX: &str = "env:";

pub fn is_valid_env_name(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    (first.is_ascii_uppercase() || first == '_')
        && chars.all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
        && name.len() <= 64
}

pub fn vendor_env_name(vendor: &str) -> Option<String> {
    if let Some((_, e, _)) = KEY_ENVS.iter().find(|(v, _, _)| *v == vendor) {
        return Some((*e).to_string());
    }
    if let Some(custom) = vendor.strip_prefix(CUSTOM_ENV_PREFIX) {
        let up = custom.trim().to_ascii_uppercase();
        if is_valid_env_name(&up) {
            return Some(up);
        }
    }
    let up = vendor.trim().to_ascii_uppercase();
    if up.ends_with("_API_KEY") && is_valid_env_name(&up) {
        return Some(up);
    }
    None
}

pub fn default_base_url(vendor: &str) -> &'static str {
    match vendor {
        "openai" | "openai-responses" => "https://api.openai.com/v1",
        "anthropic" | "claude" => "https://api.anthropic.com/v1",
        "gemini" | "google" => "https://generativelanguage.googleapis.com/v1beta",
        "openrouter" => "https://openrouter.ai/api/v1",
        "deepseek" => "https://api.deepseek.com",
        "groq" => "https://api.groq.com/openai/v1",
        "vercel" => "https://ai-gateway.vercel.sh/v1",
        "ollama" => "http://localhost:11434/v1",
        "lmstudio" => "http://localhost:1234/v1",
        "vllm" => "http://localhost:8000/v1",
        "openai-compatible" => "http://localhost:8000/v1",
        _ => "",
    }
}

pub fn base_url_env_name(vendor: &str) -> String {
    let norm = vendor.trim().to_ascii_uppercase().replace('-', "_");
    format!("FREEFALL_{norm}_BASE_URL")
}

pub fn validate_base_url(raw: &str) -> Result<String, String> {
    let url = raw.trim().trim_end_matches('/').to_string();
    if url.is_empty() {
        return Ok(String::new());
    }
    if url.contains('@') || url.chars().any(char::is_whitespace) {
        return Err("Base URL must not contain credentials or whitespace.".into());
    }
    if let Some(rest) = url.strip_prefix("https://") {
        let host = rest.split('/').next().unwrap_or("").split(':').next().unwrap_or("");
        if host.is_empty() {
            return Err("Enter a valid https:// host.".into());
        }
        return Ok(url);
    }
    if let Some(rest) = url.strip_prefix("http://") {
        let host = rest.split('/').next().unwrap_or("").split(':').next().unwrap_or("");
        let is_local = host.eq_ignore_ascii_case("localhost")
            || host == "127.0.0.1"
            || host == "::1"
            || host == "[::1]";
        if is_local || std::env::var("FREEFALL_ALLOW_CLEARTEXT_BASE_URL").as_deref() == Ok("1") {
            return Ok(url);
        }
        return Err("Use https:// for remote URLs (http:// is allowed for localhost / 127.0.0.1).".into());
    }
    Err("Base URL must start with https:// or http://.".into())
}

pub fn data_dir() -> PathBuf {
    if let Some(v) = std::env::var_os("FREEFALL_UI_DATA") {
        let p = PathBuf::from(v);
        let _ = std::fs::create_dir_all(&p);
        return p;
    }
    let p = if let Some(appdata) = std::env::var_os("APPDATA") {
        PathBuf::from(appdata).join("Freefall")
    } else if let Some(home) = std::env::var_os("USERPROFILE") {
        PathBuf::from(home).join(".freefall").join("ui")
    } else {
        PathBuf::from(".freefall")
    };
    let _ = std::fs::create_dir_all(&p);
    p
}

pub fn user_config_path() -> PathBuf {
    let home = std::env::var_os("USERPROFILE")
        .or_else(|| std::env::var_os("HOME"))
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("."));
    home.join(".config").join("freefall").join("config.toml")
}

#[cfg(windows)]
pub fn dpapi_protect(data: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData,
    };
    use windows::Win32::Foundation::LocalFree;
    use windows::core::w;

    const ENTROPY: &[u8] = b"freefall-windows-app-keys-v1";
    let src = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let ent = CRYPT_INTEGER_BLOB {
        cbData: ENTROPY.len() as u32,
        pbData: ENTROPY.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptProtectData(
            &src,
            w!("Freefall keys"),
            Some(&ent),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
        .map_err(|e| format!("CryptProtectData: {e}"))?;
        let slice = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(windows::Win32::Foundation::HLOCAL(out.pbData as *mut _)));
        Ok(slice)
    }
}

#[cfg(windows)]
pub fn dpapi_unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    use windows::Win32::Security::Cryptography::{
        CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptUnprotectData,
    };
    use windows::Win32::Foundation::LocalFree;

    const ENTROPY: &[u8] = b"freefall-windows-app-keys-v1";
    let src = CRYPT_INTEGER_BLOB {
        cbData: data.len() as u32,
        pbData: data.as_ptr() as *mut u8,
    };
    let ent = CRYPT_INTEGER_BLOB {
        cbData: ENTROPY.len() as u32,
        pbData: ENTROPY.as_ptr() as *mut u8,
    };
    let mut out = CRYPT_INTEGER_BLOB::default();
    unsafe {
        CryptUnprotectData(
            &src,
            None,
            Some(&ent),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
        .map_err(|e| format!("CryptUnprotectData: {e}"))?;
        let slice = std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec();
        let _ = LocalFree(Some(windows::Win32::Foundation::HLOCAL(out.pbData as *mut _)));
        Ok(slice)
    }
}

#[cfg(not(windows))]
pub fn dpapi_protect(data: &[u8]) -> Result<Vec<u8>, String> {
    Ok(data.to_vec())
}

#[cfg(not(windows))]
pub fn dpapi_unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
    Ok(data.to_vec())
}

pub struct KeyStore {
    pub path: PathBuf,
}

impl KeyStore {
    pub fn default_store() -> Self {
        Self {
            path: data_dir().join("keys.dpapi"),
        }
    }

    pub fn new(path: PathBuf) -> Self {
        Self { path }
    }

    fn load_map(&self) -> BTreeMap<String, String> {
        let Ok(raw) = std::fs::read(&self.path) else {
            return BTreeMap::new();
        };
        let Ok(plain) = dpapi_unprotect(&raw) else {
            return BTreeMap::new();
        };
        serde_json::from_slice(&plain).unwrap_or_default()
    }

    fn save_map(&self, map: &BTreeMap<String, String>) -> Result<(), String> {
        if let Some(p) = self.path.parent() {
            let _ = std::fs::create_dir_all(p);
        }
        let json = serde_json::to_vec(map).map_err(|e| e.to_string())?;
        let enc = dpapi_protect(&json)?;
        let tmp = self.path.with_extension("tmp");
        std::fs::write(&tmp, enc).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, &self.path).map_err(|e| e.to_string())
    }

    pub fn has(&self, vendor: &str) -> bool {
        self.source(vendor).is_some()
    }

    pub fn source(&self, vendor: &str) -> Option<&'static str> {
        let key_lookup = if vendor_env_name(vendor).is_some() {
            vendor.to_string()
        } else {
            return None;
        };
        if self.load_map().get(&key_lookup).is_some_and(|v| !v.is_empty()) {
            return Some("app");
        }
        if let Some(env) = vendor_env_name(vendor)
            && std::env::var(&env).is_ok_and(|v| !v.is_empty())
        {
            return Some("env");
        }
        None
    }

    pub fn set(&self, vendor: &str, key: &str) -> Result<(), String> {
        if vendor_env_name(vendor).is_none() {
            return Err(format!("unknown vendor or invalid env var name '{vendor}'"));
        }
        let k = key.trim();
        if k.is_empty() || k.len() > 2048 || k.chars().any(|c| c.is_whitespace() || c.is_control()) {
            return Err("That does not look like an API key.".into());
        }
        let mut map = self.load_map();
        map.insert(vendor.to_string(), k.to_string());
        self.save_map(&map)
    }

    pub fn list_custom_entries(&self) -> Vec<(String, String)> {
        self.load_map()
            .into_iter()
            .filter_map(|(k, v)| {
                if v.is_empty() || KEY_ENVS.iter().any(|(builtin, _, _)| *builtin == k) {
                    return None;
                }
                vendor_env_name(&k).map(|env| (k, env))
            })
            .collect()
    }

    pub fn raw_bytes_hash(&self) -> u64 {
        let Ok(raw) = std::fs::read(&self.path) else {
            return 0;
        };
        let mut h: u64 = 0xcbf2_9ce4_8422_2325;
        for b in raw {
            h ^= b as u64;
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
        h
    }

    pub fn remove(&self, vendor: &str) -> Result<(), String> {
        let mut map = self.load_map();
        if map.remove(vendor).is_some() {
            self.save_map(&map)?;
        }
        Ok(())
    }

    pub fn env_vars(&self) -> Vec<(String, String)> {
        let mut out = Vec::new();
        for (vendor, key) in self.load_map() {
            if !key.is_empty()
                && let Some(env) = vendor_env_name(&vendor)
            {
                out.push((env, key));
            }
        }
        out
    }

    pub fn masked(key: &str) -> &'static str {
        let _ = key;
        "••••"
    }
}

pub fn write_brain_settings(values: &[(&str, &str)], path: Option<&Path>) -> Result<PathBuf, String> {
    let p = path.map(Path::to_path_buf).unwrap_or_else(user_config_path);
    if let Some(parent) = p.parent() {
        std::fs::create_dir_all(parent).map_err(|e| e.to_string())?;
    }
    let existing = std::fs::read_to_string(&p)
        .unwrap_or_else(|_| "# Freefall settings (written by the Freefall Windows app; API keys never go here).\n".into());
    let mut pending: BTreeMap<String, String> = values
        .iter()
        .filter(|(_, v)| !v.is_empty())
        .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
        .collect();
    let mut out = Vec::new();
    let mut in_table = false;
    for line in existing.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with('[') {
            if !in_table {
                for (k, v) in std::mem::take(&mut pending) {
                    out.push(format!("{k} = \"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")));
                }
            }
            in_table = true;
        }
        if !in_table
            && let Some((lhs, _)) = trimmed.split_once('=')
        {
            let key = lhs.trim();
            if let Some(v) = pending.remove(key) {
                out.push(format!("{key} = \"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")));
                continue;
            }
        }
        out.push(line.to_string());
    }
    if !pending.is_empty() {
        let pos = out.iter().position(|l| l.trim().starts_with('[')).unwrap_or(out.len());
        let extra: Vec<String> = pending
            .into_iter()
            .map(|(k, v)| format!("{k} = \"{}\"", v.replace('\\', "\\\\").replace('"', "\\\"")))
            .collect();
        out.splice(pos..pos, extra);
    }
    std::fs::write(&p, out.join("\n") + "\n").map_err(|e| e.to_string())?;
    Ok(p)
}
