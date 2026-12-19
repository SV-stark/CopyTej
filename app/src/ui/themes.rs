use gpui_kit::component::{Theme, ThemeMode};
use gpui_kit::{App, Hsla, Window, rgb};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemePreference {
    System,
    Light,
    Dark,
    TokyoNight,
    CatppuccinMocha,
    Nord,
    GruvboxDark,
    SolarizedLight,
}

struct Palette {
    is_dark: bool,
    background: u32,
    foreground: u32,
    surface: u32,
    muted: u32,
    muted_fg: u32,
    border: u32,
    accent: u32,
    primary: u32,
    primary_fg: u32,
    primary_hover: u32,
    success: u32,
    warning: u32,
    danger: u32,
    info: u32,
}

impl ThemePreference {
    pub const ALL: &'static [Self] = &[
        Self::System,
        Self::Light,
        Self::Dark,
        Self::TokyoNight,
        Self::CatppuccinMocha,
        Self::Nord,
        Self::GruvboxDark,
        Self::SolarizedLight,
    ];

    pub fn from_setting(val: Option<&str>) -> Self {
        match val {
            Some("light") => Self::Light,
            Some("dark") => Self::Dark,
            Some("tokyo_night") => Self::TokyoNight,
            Some("catppuccin_mocha") => Self::CatppuccinMocha,
            Some("nord") => Self::Nord,
            Some("gruvbox_dark") => Self::GruvboxDark,
            Some("solarized_light") => Self::SolarizedLight,
            _ => Self::System,
        }
    }

    pub fn as_setting(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Light => "light",
            Self::Dark => "dark",
            Self::TokyoNight => "tokyo_night",
            Self::CatppuccinMocha => "catppuccin_mocha",
            Self::Nord => "nord",
            Self::GruvboxDark => "gruvbox_dark",
            Self::SolarizedLight => "solarized_light",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::System => "System",
            Self::Light => "Light",
            Self::Dark => "Dark",
            Self::TokyoNight => "Tokyo Night",
            Self::CatppuccinMocha => "Catppuccin",
            Self::Nord => "Nord",
            Self::GruvboxDark => "Gruvbox",
            Self::SolarizedLight => "Solarized",
        }
    }

    pub fn id(self) -> &'static str {
        match self {
            Self::System => "theme-system",
            Self::Light => "theme-light",
            Self::Dark => "theme-dark",
            Self::TokyoNight => "theme-tokyo-night",
            Self::CatppuccinMocha => "theme-catppuccin",
            Self::Nord => "theme-nord",
            Self::GruvboxDark => "theme-gruvbox",
            Self::SolarizedLight => "theme-solarized",
        }
    }

    /// Preview swatch color for the Settings appearance picker.
    pub fn swatch_color(self) -> Option<Hsla> {
        self.palette().map(|p| rgb(p.primary).into())
    }

    fn palette(self) -> Option<Palette> {
        match self {
            Self::System | Self::Light | Self::Dark => None,
            Self::TokyoNight => Some(Palette {
                is_dark: true,
                background: 0x1a1b26,
                foreground: 0xc0caf5,
                surface: 0x24283b,
                muted: 0x1f2335,
                muted_fg: 0x9aa5ce,
                border: 0x3b4261,
                accent: 0x292e42,
                primary: 0x7aa2f7,
                primary_fg: 0x15161e,
                primary_hover: 0x89b4fa,
                success: 0x9ece6a,
                warning: 0xe0af68,
                danger: 0xf7768e,
                info: 0x7dcfff,
            }),
            Self::CatppuccinMocha => Some(Palette {
                is_dark: true,
                background: 0x1e1e2e,
                foreground: 0xcdd6f4,
                surface: 0x28283c,
                muted: 0x181825,
                muted_fg: 0xa6adc8,
                border: 0x45475a,
                accent: 0x313244,
                primary: 0xcba6f7,
                primary_fg: 0x11111b,
                primary_hover: 0xd8baf9,
                success: 0xa6e3a1,
                warning: 0xf9e2af,
                danger: 0xf38ba8,
                info: 0x89dceb,
            }),
            Self::Nord => Some(Palette {
                is_dark: true,
                background: 0x2e3440,
                foreground: 0xeceff4,
                surface: 0x3b4252,
                muted: 0x353c4a,
                muted_fg: 0xd8dee9,
                border: 0x4c566a,
                accent: 0x434c5e,
                primary: 0x88c0d0,
                primary_fg: 0x242933,
                primary_hover: 0x8fbcbb,
                success: 0xa3be8c,
                warning: 0xebcb8b,
                danger: 0xbf616a,
                info: 0x81a1c1,
            }),
            Self::GruvboxDark => Some(Palette {
                is_dark: true,
                background: 0x282828,
                foreground: 0xebdbb2,
                surface: 0x32302f,
                muted: 0x1d2021,
                muted_fg: 0xbdae93,
                border: 0x504945,
                accent: 0x3c3836,
                primary: 0xd79921,
                primary_fg: 0x1d2021,
                primary_hover: 0xfabd2f,
                success: 0x98971a,
                warning: 0xd65d0e,
                danger: 0xcc241d,
                info: 0x458588,
            }),
            Self::SolarizedLight => Some(Palette {
                is_dark: false,
                background: 0xfdf6e3,
                foreground: 0x586e75,
                surface: 0xeee8d5,
                muted: 0xf5efdc,
                muted_fg: 0x657b83,
                border: 0xd3cbb8,
                accent: 0xe6dfc9,
                primary: 0x268bd2,
                primary_fg: 0xfdf6e3,
                primary_hover: 0x1e76b8,
                success: 0x859900,
                warning: 0xb58900,
                danger: 0xdc322f,
                info: 0x2aa198,
            }),
        }
    }

    pub fn apply(self, window: &mut Window, cx: &mut App) {
        match self {
            Self::System => Theme::sync_system_appearance(Some(window), cx),
            Self::Light => Theme::change(ThemeMode::Light, Some(window), cx),
            Self::Dark => Theme::change(ThemeMode::Dark, Some(window), cx),
            custom => {
                if let Some(p) = custom.palette() {
                    let mode = if p.is_dark {
                        ThemeMode::Dark
                    } else {
                        ThemeMode::Light
                    };
                    Theme::change(mode, Some(window), cx);
                    Theme::update(cx, |theme| {
                        let c = &mut theme.colors;
                        c.background = rgb(p.background).into();
                        c.foreground = rgb(p.foreground).into();
                        c.secondary = rgb(p.surface).into();
                        c.secondary_foreground = rgb(p.foreground).into();
                        c.popover = rgb(p.surface).into();
                        c.popover_foreground = rgb(p.foreground).into();
                        c.muted = rgb(p.muted).into();
                        c.muted_foreground = rgb(p.muted_fg).into();
                        c.border = rgb(p.border).into();
                        c.input = rgb(p.border).into();
                        c.accent = rgb(p.accent).into();
                        c.accent_foreground = rgb(p.foreground).into();
                        c.primary = rgb(p.primary).into();
                        c.primary_foreground = rgb(p.primary_fg).into();
                        c.primary_hover = rgb(p.primary_hover).into();
                        c.primary_active = rgb(p.primary_hover).into();
                        c.progress_bar = rgb(p.primary).into();
                        c.success = rgb(p.success).into();
                        c.warning = rgb(p.warning).into();
                        c.danger = rgb(p.danger).into();
                        c.info = rgb(p.info).into();
                    });
                }
            }
        }
    }
}
