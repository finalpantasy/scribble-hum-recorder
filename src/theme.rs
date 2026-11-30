//! Warm graphite + ember palette (matches the orange-to-raspberry logo), dark or light.

pub type Rgb = (u8, u8, u8);

#[derive(Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub base: Rgb,
    pub raised: Rgb,
    pub border: Rgb,
    pub text: Rgb,
    pub faint: Rgb,
    pub accent: Rgb,
    pub accent_alt: Rgb,
    pub on_accent: Rgb,
    pub warm: Rgb,
    pub red: Rgb,
    /// Alpha of the body tint over the acrylic backdrop.
    pub tint: u8,
}

pub fn palette(dark: bool) -> Palette {
    if dark {
        Palette {
            dark,
            base: (34, 27, 30),
            raised: (60, 47, 52),
            border: (102, 82, 88),
            text: (248, 243, 241),
            faint: (196, 178, 178),
            accent: (196, 72, 38),
            accent_alt: (255, 156, 96),
            on_accent: (255, 250, 247),
            warm: (0xf0, 0xc6, 0x74),
            red: (0xff, 0x6e, 0x7a),
            tint: 180,
        }
    } else {
        Palette {
            dark,
            base: (251, 246, 243),
            raised: (242, 228, 222),
            border: (204, 176, 166),
            text: (44, 30, 32),
            faint: (112, 92, 94),
            accent: (190, 66, 32),
            accent_alt: (166, 54, 22),
            on_accent: (255, 250, 247),
            warm: (0xa4, 0x66, 0x00),
            red: (0xc8, 0x32, 0x4c),
            tint: 210,
        }
    }
}

/// True when Windows apps use the dark theme.
pub fn system_dark() -> bool {
    use windows::core::w;
    use windows::Win32::System::Registry::*;
    let mut v = 1u32;
    let mut n = 4u32;
    unsafe {
        let _ = RegGetValueW(
            HKEY_CURRENT_USER,
            w!("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize"),
            w!("AppsUseLightTheme"),
            RRF_RT_REG_DWORD,
            None,
            Some(&mut v as *mut _ as _),
            Some(&mut n),
        );
    }
    v == 0
}
