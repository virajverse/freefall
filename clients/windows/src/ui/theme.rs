//! Freefall design tokens — 1:1 port of `app/Sources/FreefallClient/UI/Theme.swift`.
//!
//! Every colour, font, radius, spacing, gradient and accessibility flag used
//! by the Windows UI and overlay comes from here.

use freefall_client_core::buddy::BuddyState;
use freefall_client_core::draw::color_rgba;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Rgba {
    pub r: f32,
    pub g: f32,
    pub b: f32,
    pub a: f32,
}

impl Rgba {
    pub const fn from_hex(hex: u32, a: f32) -> Self {
        Self {
            r: ((hex >> 16) & 0xFF) as f32 / 255.0,
            g: ((hex >> 8) & 0xFF) as f32 / 255.0,
            b: (hex & 0xFF) as f32 / 255.0,
            a,
        }
    }

    pub const fn with_alpha(self, alpha: f32) -> Self {
        Self {
            a: self.a * alpha,
            ..self
        }
    }

    pub const WHITE: Self = Self::from_hex(0xFFFFFF, 1.0);
    pub const BLACK: Self = Self::from_hex(0x000000, 1.0);
    pub const CLEAR: Self = Self::from_hex(0x000000, 0.0);
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DynamicColor {
    pub light: u32,
    pub dark: u32,
    pub la: f32,
    pub da: f32,
}

impl DynamicColor {
    pub const fn new(light: u32, dark: u32) -> Self {
        Self {
            light,
            dark,
            la: 1.0,
            da: 1.0,
        }
    }
    pub const fn alpha(light: u32, dark: u32, la: f32, da: f32) -> Self {
        Self { light, dark, la, da }
    }
    pub const fn resolve(self, dark: bool) -> Rgba {
        if dark {
            Rgba::from_hex(self.dark, self.da)
        } else {
            Rgba::from_hex(self.light, self.la)
        }
    }
}

pub mod palette {
    use super::DynamicColor;

    pub const CANOPY: DynamicColor = DynamicColor::new(0xFF6233, 0xFF7246);
    pub const CANOPY_HI: DynamicColor = DynamicColor::new(0xFF8F61, 0xFF9C73);
    pub const CANOPY_DEEP: DynamicColor = DynamicColor::new(0xE34A1C, 0xF0582B);
    pub const CANOPY_SOFT: DynamicColor = DynamicColor::alpha(0xFF6233, 0xFF7246, 0.12, 0.16);
    pub const SKY: DynamicColor = DynamicColor::new(0x5E9BFF, 0x7EAFFF);
    pub const HOLD: DynamicColor = DynamicColor::new(0xF2A600, 0xFFBB2E);
    pub const HOLD_DEEP: DynamicColor = DynamicColor::new(0xD48A00, 0xE8A010);
    pub const CUTAWAY: DynamicColor = DynamicColor::new(0xE3365A, 0xFF5577);
    pub const LANDED: DynamicColor = DynamicColor::new(0x1FA971, 0x38C98B);
    pub const INK: DynamicColor = DynamicColor::new(0x15171C, 0xF3F4F7);
    pub const INK2: DynamicColor = DynamicColor::new(0x5A606C, 0xA4A9B5);
    pub const INK3: DynamicColor = DynamicColor::new(0x8C919C, 0x6D7380);
    pub const HAIRLINE: DynamicColor = DynamicColor::alpha(0x15171C, 0xFFFFFF, 0.10, 0.09);
    pub const HAIRLINE_STRONG: DynamicColor = DynamicColor::alpha(0x15171C, 0xFFFFFF, 0.16, 0.16);
    pub const SURFACE: DynamicColor = DynamicColor::new(0xFFFFFF, 0x1D1F26);
    pub const SURFACE_SUNKEN: DynamicColor = DynamicColor::new(0xF2F3F5, 0x15171C);
    pub const MATERIAL_TINT: DynamicColor = DynamicColor::alpha(0xFFFFFF, 0x1E2028, 0.88, 0.90);
    pub const STRATOS: DynamicColor = DynamicColor::new(0x0E1222, 0x0E1222);

    pub const ALTITUDE_STOPS: [u32; 4] = [0x8DB3EC, 0xC9D3EA, 0xF6C9A8, 0xF4A27C];
}

pub mod radius {
    pub const BUBBLE: f32 = 14.0;
    pub const POPOVER: f32 = 14.0;
    pub const WINDOW: f32 = 12.0;
    pub const CARD: f32 = 10.0;
    pub const FIELD: f32 = 8.0;
    pub const BUTTON: f32 = 7.0;
    pub const SEGMENT: f32 = 7.0;
    pub const KEYCAP: f32 = 8.0;
}

pub mod space {
    pub const S4: f32 = 4.0;
    pub const S6: f32 = 6.0;
    pub const S8: f32 = 8.0;
    pub const S12: f32 = 12.0;
    pub const S16: f32 = 16.0;
    pub const S20: f32 = 20.0;
    pub const S24: f32 = 24.0;
    pub const S32: f32 = 32.0;
    pub const POPOVER_PADDING: f32 = 14.0;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TypeStyle {
    Display,
    Title,
    Headline,
    Body,
    Bubble,
    Label,
    Callout,
    Caption,
    Mono,
    MonoStrong,
}

impl TypeStyle {
    pub fn size(self) -> f32 {
        match self {
            Self::Display => 26.0,
            Self::Title => 15.0,
            Self::Headline => 13.0,
            Self::Body => 13.0,
            Self::Bubble => 13.5,
            Self::Label => 12.0,
            Self::Callout => 12.0,
            Self::Caption => 11.0,
            Self::Mono | Self::MonoStrong => 11.0,
        }
    }

    pub fn weight(self) -> u32 {
        match self {
            Self::Display | Self::Title | Self::Headline | Self::Label | Self::MonoStrong => 600,
            Self::Bubble | Self::Caption => 500,
            Self::Body | Self::Callout | Self::Mono => 400,
        }
    }

    pub fn is_mono(self) -> bool {
        matches!(self, Self::Mono | Self::MonoStrong)
    }
}

pub fn gradient_colors(state: BuddyState, dark: bool) -> [Rgba; 3] {
    match state {
        BuddyState::Waiting | BuddyState::Paused => [
            palette::HOLD.resolve(dark).with_alpha(0.85),
            palette::HOLD.resolve(dark),
            palette::HOLD_DEEP.resolve(dark),
        ],
        BuddyState::Error => [
            palette::CUTAWAY.resolve(dark).with_alpha(0.85),
            palette::CUTAWAY.resolve(dark),
            palette::CUTAWAY.resolve(dark),
        ],
        _ => [
            palette::CANOPY_HI.resolve(dark),
            palette::CANOPY.resolve(dark),
            palette::CANOPY_DEEP.resolve(dark),
        ],
    }
}

pub fn state_dot_color(state: BuddyState, dark: bool) -> Rgba {
    match state {
        BuddyState::Waiting | BuddyState::Paused => palette::HOLD.resolve(dark),
        BuddyState::Error => palette::CUTAWAY.resolve(dark),
        BuddyState::Done => palette::LANDED.resolve(dark),
        _ => palette::CANOPY.resolve(dark),
    }
}

pub fn parse_draw_color(spec: Option<&str>, dark: bool) -> Rgba {
    if let Some([r, g, b, a]) = color_rgba(spec) {
        Rgba { r, g, b, a }
    } else {
        palette::CANOPY.resolve(dark)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ThemeMode {
    #[default]
    System,
    Light,
    Dark,
}

impl ThemeMode {
    pub fn from_str(s: &str) -> Self {
        match s {
            "light" => Self::Light,
            "dark" => Self::Dark,
            _ => Self::System,
        }
    }
    pub fn as_str(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
        }
    }
}

pub fn resolve_dark(mode: ThemeMode) -> bool {
    match mode {
        ThemeMode::Light => false,
        ThemeMode::Dark => true,
        ThemeMode::System => system_prefers_dark(),
    }
}

#[cfg(windows)]
pub fn system_prefers_dark() -> bool {
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;

    let mut val: u32 = 1;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    // SAFETY: reads a 4-byte DWORD from HKCU Personalize.
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    ok.is_ok() && val == 0
}

#[cfg(not(windows))]
pub fn system_prefers_dark() -> bool {
    false
}

#[cfg(windows)]
pub fn reduce_motion() -> bool {
    if std::env::var_os("FREEFALL_REDUCE_MOTION").is_some_and(|v| v == "1") {
        return true;
    }
    use windows::Win32::UI::WindowsAndMessaging::{
        SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW,
    };

    let mut anim: i32 = 1;
    // SAFETY: writes an i32 boolean into `anim`.
    let ok = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(&mut anim as *mut i32 as *mut _),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    ok.is_ok() && anim == 0
}

#[cfg(not(windows))]
pub fn reduce_motion() -> bool {
    std::env::var_os("FREEFALL_REDUCE_MOTION").is_some_and(|v| v == "1")
}

#[cfg(windows)]
pub fn reduce_transparency() -> bool {
    if std::env::var_os("FREEFALL_SOLID").is_some_and(|v| v == "1") {
        return true;
    }
    use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
    use windows::core::w;

    let mut val: u32 = 1;
    let mut size: u32 = std::mem::size_of::<u32>() as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("EnableTransparency"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut val as *mut u32 as *mut _),
            Some(&mut size),
        )
    };
    ok.is_ok() && val == 0
}

#[cfg(not(windows))]
pub fn reduce_transparency() -> bool {
    std::env::var_os("FREEFALL_SOLID").is_some_and(|v| v == "1")
}

pub fn surface_fill(dark: bool) -> Rgba {
    if reduce_transparency() {
        palette::SURFACE.resolve(dark)
    } else {
        palette::MATERIAL_TINT.resolve(dark)
    }
}

pub fn surface_stroke(dark: bool) -> (Rgba, f32) {
    (palette::HAIRLINE.resolve(dark), 0.75)
}
