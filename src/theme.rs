//! Colour themes. Every colour the TUI draws comes from the active theme's [`Palette`].
//!
//! `Default` keeps the original look (the terminal's own cyan / green / yellow / red, so it
//! follows the user's terminal colour scheme); the named themes use fixed RGB values.

use ratatui::style::Color;
use serde::{Deserialize, Deserializer, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Theme {
    #[default]
    Default,
    TokyoNight,
    CatppuccinMocha,
    Gruvbox,
    Nord,
    MinimalMono,
}

/// Every colour role the UI uses.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Palette {
    /// Focus, selection, active pills, brand.
    pub accent: Color,
    /// Secondary accent: selector chevrons and the time stepper's AM/PM chip.
    pub accent_alt: Color,
    /// Success, attended, approved.
    pub ok: Color,
    /// Pending, holidays, on-the-edge.
    pub warn: Color,
    /// Errors, rejected, below target.
    pub err: Color,
    /// Quiet notes and hints.
    pub muted: Color,
    /// Labels and secondary text.
    pub soft: Color,
    /// Background of the selected table / list row.
    pub highlight_bg: Color,
    /// Background of chips and focused inputs.
    pub chip_bg: Color,
    /// Empty slider tracks, donut remainders, rules.
    pub divider: Color,
    /// Text drawn on top of an `accent` / `ok` / `warn` pill.
    pub text_on_accent: Color,
    /// Background of an inactive (cancelled / rejected) pill.
    pub inactive: Color,
}

const fn rgb(hex: u32) -> Color {
    Color::Rgb((hex >> 16) as u8, (hex >> 8) as u8, hex as u8)
}

impl Theme {
    pub const ALL: [Theme; 6] = [
        Theme::Default,
        Theme::TokyoNight,
        Theme::CatppuccinMocha,
        Theme::Gruvbox,
        Theme::Nord,
        Theme::MinimalMono,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Theme::Default => "Default",
            Theme::TokyoNight => "Tokyo Night",
            Theme::CatppuccinMocha => "Catppuccin Mocha",
            Theme::Gruvbox => "Gruvbox",
            Theme::Nord => "Nord",
            Theme::MinimalMono => "Minimal Mono",
        }
    }

    /// The `config.json` spelling (`tokyo_night`).
    pub fn key(self) -> &'static str {
        match self {
            Theme::Default => "default",
            Theme::TokyoNight => "tokyo_night",
            Theme::CatppuccinMocha => "catppuccin_mocha",
            Theme::Gruvbox => "gruvbox",
            Theme::Nord => "nord",
            Theme::MinimalMono => "minimal_mono",
        }
    }

    /// Lenient lookup: `tokyo_night`, `tokyo-night`, `Tokyo Night`, `TokyoNight` all match.
    pub fn from_key(s: &str) -> Option<Theme> {
        let norm: String = s
            .trim()
            .chars()
            .filter(|c| !matches!(c, '_' | '-' | ' '))
            .flat_map(char::to_lowercase)
            .collect();
        Theme::ALL
            .into_iter()
            .find(|t| t.key().replace('_', "") == norm)
    }

    fn index(self) -> usize {
        Theme::ALL.iter().position(|&t| t == self).unwrap_or(0)
    }

    pub fn next(self) -> Theme {
        Theme::ALL[(self.index() + 1) % Theme::ALL.len()]
    }

    pub fn prev(self) -> Theme {
        Theme::ALL[(self.index() + Theme::ALL.len() - 1) % Theme::ALL.len()]
    }

    pub fn palette(self) -> Palette {
        match self {
            Theme::Default => Palette {
                accent: Color::Cyan,
                accent_alt: Color::Cyan,
                ok: Color::Green,
                warn: Color::Yellow,
                err: Color::Red,
                muted: Color::DarkGray,
                soft: Color::Gray,
                highlight_bg: Color::Indexed(236),
                chip_bg: Color::Indexed(236),
                divider: Color::Indexed(238),
                text_on_accent: Color::Black,
                inactive: Color::Indexed(240),
            },
            Theme::TokyoNight => Palette {
                accent: rgb(0x7aa2f7),
                accent_alt: rgb(0xbb9af7),
                ok: rgb(0x9ece6a),
                warn: rgb(0xe0af68),
                err: rgb(0xf7768e),
                muted: rgb(0x737aa2),
                soft: rgb(0xa9b1d6),
                highlight_bg: rgb(0x292e42),
                chip_bg: rgb(0x2f344d),
                divider: rgb(0x3b4261),
                text_on_accent: rgb(0x1a1b26),
                inactive: rgb(0x545c7e),
            },
            Theme::CatppuccinMocha => Palette {
                accent: rgb(0xcba6f7),
                accent_alt: rgb(0x89b4fa),
                ok: rgb(0xa6e3a1),
                warn: rgb(0xf9e2af),
                err: rgb(0xf38ba8),
                muted: rgb(0xa6adc8),
                soft: rgb(0xbac2de),
                highlight_bg: rgb(0x313244),
                chip_bg: rgb(0x45475a),
                divider: rgb(0x45475a),
                text_on_accent: rgb(0x1e1e2e),
                inactive: rgb(0x585b70),
            },
            Theme::Gruvbox => Palette {
                accent: rgb(0xfabd2f),
                accent_alt: rgb(0x8ec07c),
                ok: rgb(0xb8bb26),
                warn: rgb(0xfe8019),
                err: rgb(0xfb4934),
                muted: rgb(0xa89984),
                soft: rgb(0xd5c4a1),
                highlight_bg: rgb(0x3c3836),
                chip_bg: rgb(0x504945),
                divider: rgb(0x504945),
                text_on_accent: rgb(0x282828),
                inactive: rgb(0x665c54),
            },
            Theme::Nord => Palette {
                accent: rgb(0x88c0d0),
                accent_alt: rgb(0x8fbcbb),
                ok: rgb(0xa3be8c),
                warn: rgb(0xebcb8b),
                err: rgb(0xbf616a),
                muted: rgb(0x616e88),
                soft: rgb(0x81a1c1),
                highlight_bg: rgb(0x3b4252),
                chip_bg: rgb(0x434c5e),
                divider: rgb(0x4c566a),
                text_on_accent: rgb(0x2e3440),
                inactive: rgb(0x4c566a),
            },
            Theme::MinimalMono => Palette {
                accent: rgb(0xffffff),
                accent_alt: rgb(0xd0d0d0),
                ok: rgb(0xc8d6c8),
                warn: rgb(0xe6dcc0),
                err: rgb(0xe8b4b4),
                muted: rgb(0x707070),
                soft: rgb(0xb0b0b0),
                highlight_bg: rgb(0x303030),
                chip_bg: rgb(0x3a3a3a),
                divider: rgb(0x444444),
                text_on_accent: rgb(0x000000),
                inactive: rgb(0x5a5a5a),
            },
        }
    }
}

/// Unknown names fall back to `Default` instead of failing the whole `config.json`.
impl<'de> Deserialize<'de> for Theme {
    fn deserialize<D: Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(d)?;
        Ok(Theme::from_key(&raw).unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_round_trips_through_serde() {
        for t in Theme::ALL {
            let json = serde_json::to_string(&t).unwrap();
            assert_eq!(json, format!("\"{}\"", t.key()));
            assert_eq!(serde_json::from_str::<Theme>(&json).unwrap(), t);
        }
        assert_eq!(serde_json::to_string(&Theme::CatppuccinMocha).unwrap(), "\"catppuccin_mocha\"");
    }

    #[test]
    fn lenient_names_and_unknown_fallback() {
        assert_eq!(Theme::from_key("Tokyo Night"), Some(Theme::TokyoNight));
        assert_eq!(Theme::from_key("tokyo-night"), Some(Theme::TokyoNight));
        assert_eq!(Theme::from_key("MinimalMono"), Some(Theme::MinimalMono));
        assert_eq!(Theme::from_key("solarized"), None);
        assert_eq!(serde_json::from_str::<Theme>("\"solarized\"").unwrap(), Theme::Default);
    }

    #[test]
    fn cycles_through_all_six() {
        let mut t = Theme::Default;
        let mut seen = Vec::new();
        for _ in 0..Theme::ALL.len() {
            seen.push(t);
            t = t.next();
        }
        assert_eq!(t, Theme::Default, "wraps after six");
        assert_eq!(seen, Theme::ALL.to_vec());
        for t in Theme::ALL {
            assert_eq!(t.next().prev(), t);
            assert_eq!(t.prev().next(), t);
        }
        assert_eq!(Theme::Default.prev(), Theme::MinimalMono);
    }

    #[test]
    fn default_palette_is_the_original_look() {
        let p = Theme::Default.palette();
        assert_eq!((p.accent, p.ok, p.warn, p.err), (Color::Cyan, Color::Green, Color::Yellow, Color::Red));
        assert_eq!((p.muted, p.soft), (Color::DarkGray, Color::Gray));
        assert_eq!((p.highlight_bg, p.divider, p.text_on_accent), (Color::Indexed(236), Color::Indexed(238), Color::Black));
    }

    #[test]
    fn named_themes_use_their_signature_colours() {
        assert_eq!(Theme::TokyoNight.palette().accent, Color::Rgb(0x7a, 0xa2, 0xf7));
        assert_eq!(Theme::CatppuccinMocha.palette().err, Color::Rgb(0xf3, 0x8b, 0xa8));
        assert_eq!(Theme::Gruvbox.palette().warn, Color::Rgb(0xfe, 0x80, 0x19));
        assert_eq!(Theme::Nord.palette().ok, Color::Rgb(0xa3, 0xbe, 0x8c));
        for t in Theme::ALL {
            let p = t.palette();
            assert_ne!(p.accent, p.text_on_accent, "{t:?}: pills stay readable");
            assert_ne!(p.accent, p.muted, "{t:?}");
        }
        let labels: std::collections::HashSet<_> = Theme::ALL.iter().map(|t| t.label()).collect();
        assert_eq!(labels.len(), 6);
    }
}
