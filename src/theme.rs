//! Light/dark and the colourway, resolved to the colours the glass surfaces use.

use windows::UI::ViewManagement::{UIColorType, UISettings};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::System::Registry::{HKEY_CURRENT_USER, RRF_RT_REG_DWORD, RegGetValueW};
use windows::core::w;

use crate::gfx::rgba;
use crate::settings::{Colourway, Settings, Theme};

#[derive(Clone, Copy, Debug)]
pub struct Palette {
    pub dark: bool,
    /// Highlighted petal, progress fill, buttons: a top and a bottom stop.
    pub accent: (D2D1_COLOR_F, D2D1_COLOR_F),
    pub on_accent: D2D1_COLOR_F,
    /// Laid over the frosted backdrop.
    pub glass_tint: D2D1_COLOR_F,
    pub petal_top: D2D1_COLOR_F,
    pub petal_bottom: D2D1_COLOR_F,
    pub rim_bright: D2D1_COLOR_F,
    pub rim_dim: D2D1_COLOR_F,
    pub label: D2D1_COLOR_F,
    pub label_dim: D2D1_COLOR_F,
    pub core: D2D1_COLOR_F,
    pub shadow: D2D1_COLOR_F,
    pub danger: D2D1_COLOR_F,
}

pub fn system_dark() -> bool {
    let mut v: u32 = 1;
    let mut n = 4u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!(r"Software\Microsoft\Windows\CurrentVersion\Themes\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut u32 as *mut _),
            Some(&mut n),
        );
    }
    v == 0
}

pub fn system_accent() -> (u8, u8, u8) {
    UISettings::new()
        .and_then(|s| s.GetColorValue(UIColorType::Accent))
        .map(|c| (c.R, c.G, c.B))
        .unwrap_or((0x00, 0x67, 0xC0))
}

fn mix(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (u8, u8, u8) {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    (f(a.0, b.0), f(a.1, b.1), f(a.2, b.2))
}

pub fn accent_rgb(c: Colourway) -> ((u8, u8, u8), (u8, u8, u8)) {
    match c {
        Colourway::Apricot => ((0xFF, 0x9A, 0x5C), (0xFF, 0x62, 0x1F)),
        Colourway::Mint => ((0x4F, 0xD8, 0xA9), (0x12, 0xA5, 0x78)),
        Colourway::Lavender => ((0xA8, 0x98, 0xFF), (0x74, 0x5C, 0xF5)),
        Colourway::Rose => ((0xFF, 0x86, 0xA8), (0xF0, 0x46, 0x7A)),
        Colourway::Graphite => ((0x8C, 0x8C, 0x96), (0x55, 0x55, 0x60)),
        Colourway::Accent => {
            let a = system_accent();
            (mix(a, (255, 255, 255), 0.18), mix(a, (0, 0, 0), 0.08))
        }
    }
}

pub fn palette(s: &Settings) -> Palette {
    let dark = match s.theme {
        Theme::System => system_dark(),
        Theme::Light => false,
        Theme::Dark => true,
    };
    let (a1, a2) = accent_rgb(s.colourway);
    let accent = (rgba(a1.0, a1.1, a1.2, 1.0), rgba(a2.0, a2.1, a2.2, 1.0));
    if dark {
        Palette {
            dark,
            accent,
            on_accent: rgba(255, 255, 255, 1.0),
            glass_tint: rgba(18, 18, 22, 0.42),
            petal_top: rgba(255, 255, 255, 0.16),
            petal_bottom: rgba(255, 255, 255, 0.07),
            rim_bright: rgba(255, 255, 255, 0.55),
            rim_dim: rgba(255, 255, 255, 0.10),
            label: rgba(255, 255, 255, 0.94),
            label_dim: rgba(255, 255, 255, 0.62),
            core: rgba(28, 28, 32, 0.55),
            shadow: rgba(0, 0, 0, 0.55),
            danger: rgba(0xFF, 0x6B, 0x6B, 1.0),
        }
    } else {
        Palette {
            dark,
            accent,
            on_accent: rgba(255, 255, 255, 1.0),
            glass_tint: rgba(255, 255, 255, 0.30),
            petal_top: rgba(255, 255, 255, 0.78),
            petal_bottom: rgba(255, 255, 255, 0.52),
            rim_bright: rgba(255, 255, 255, 0.95),
            rim_dim: rgba(255, 255, 255, 0.35),
            label: rgba(0x26, 0x22, 0x20, 0.92),
            label_dim: rgba(0x26, 0x22, 0x20, 0.58),
            core: rgba(255, 255, 255, 0.62),
            shadow: rgba(30, 20, 10, 0.30),
            danger: rgba(0xD9, 0x3B, 0x3B, 1.0),
        }
    }
}
