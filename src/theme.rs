//! Graphite + teal palette (same family as Snipping Tool UL), dark or light.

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
            base: (20, 32, 37),
            raised: (40, 60, 67),
            border: (74, 99, 107),
            text: (242, 245, 250),
            faint: (169, 181, 199),
            accent: (0, 124, 145),
            accent_alt: (83, 200, 214),
            on_accent: (249, 251, 248),
            warm: (0xf0, 0xc6, 0x74),
            red: (0xff, 0x6e, 0x7a),
            tint: 180,
        }
    } else {
        Palette {
            dark,
            base: (245, 249, 248),
            raised: (220, 233, 232),
            border: (148, 178, 180),
            text: (28, 37, 53),
            faint: (88, 102, 124),
            accent: (0, 124, 145),
            accent_alt: (0, 106, 124),
            on_accent: (0xf9, 0xfb, 0xf8),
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
