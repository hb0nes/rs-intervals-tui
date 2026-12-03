use ratatui::{buffer::Buffer, style::Color};
use serde::{Deserialize, Deserializer, Serialize};

use crate::ui::{
    ACCENT, ACTUAL, ACTUAL_DIM, EASY, EDGE, FATIGUE, FATIGUE_DIM, FORM_DIM, HARD, MUTED, ORANGE,
    PLAN, PLAN_DIM, TINT, ZONES,
};

/// Colour schemes. Rendering uses the classic palette's colours as roles; a theme remaps those
/// roles in the finished frame, the way a terminal colour scheme remaps the ANSI colours.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    /// The terminal's own palette.
    #[default]
    Classic,
    Midnight,
    Ember,
    Forest,
    Neon,
    Sorbet,
    Lavender,
    Mint,
}

/// A theme's colour for each role. Zones run z1, easy, yellow, orange, hard, fatigue, z7.
struct Palette {
    actual: u32,
    plan: u32,
    fatigue: u32,
    muted: u32,
    edge: u32,
    easy: u32,
    hard: u32,
    orange: u32,
    yellow: u32,
    z1: u32,
    z7: u32,
    white: u32,
    accent: u32,
    tint: u32,
    /// Default text, for themes that soften it.
    text: Option<u32>,
}

const fn rgb(v: u32) -> Color {
    Color::Rgb((v >> 16) as u8, (v >> 8) as u8, v as u8)
}

/// Mixes a colour toward a dark background, for the dimmed weeks.
fn dim(v: u32, amount: f64) -> Color {
    let base = [22.0, 22.0, 28.0];
    let channel = |i: usize, shift: u32| {
        let c = f64::from((v >> shift) as u8);
        (base[i] + (c - base[i]) * amount).round() as u8
    };
    Color::Rgb(channel(0, 16), channel(1, 8), channel(2, 0))
}

impl Theme {
    pub const ALL: [Theme; 8] = [
        Self::Classic,
        Self::Midnight,
        Self::Ember,
        Self::Forest,
        Self::Neon,
        Self::Sorbet,
        Self::Lavender,
        Self::Mint,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Classic => "classic",
            Self::Midnight => "midnight",
            Self::Ember => "ember",
            Self::Forest => "forest",
            Self::Neon => "neon",
            Self::Sorbet => "sorbet",
            Self::Lavender => "lavender",
            Self::Mint => "mint",
        }
    }

    pub fn next(self) -> Self {
        let i = Self::ALL.iter().position(|&t| t == self).unwrap_or(0);
        Self::ALL[(i + 1) % Self::ALL.len()]
    }

    fn palette(self) -> Option<Palette> {
        Some(match self {
            Self::Classic => return None,
            Self::Midnight => Palette {
                actual: 0x6cb6ff,
                plan: 0x8b8cf7,
                fatigue: 0xf778ba,
                muted: 0xa9b1d6,
                edge: 0x4a5072,
                easy: 0x7ee0a1,
                hard: 0xff6b81,
                orange: 0xff9e64,
                yellow: 0xf5d76e,
                z1: 0x5fb3b3,
                z7: 0xb07cff,
                white: 0xe6eaf6,
                accent: 0xd38cff,
                tint: 0x2c2346,
                text: None,
            },
            Self::Ember => Palette {
                actual: 0xffc66b,
                plan: 0xd99a7a,
                fatigue: 0xff6f91,
                muted: 0xc8b8a6,
                edge: 0x6e5a4b,
                easy: 0xa3d977,
                hard: 0xff5f56,
                orange: 0xff8c42,
                yellow: 0xffe08a,
                z1: 0x6fb7a8,
                z7: 0xc86bd1,
                white: 0xfff3e0,
                accent: 0xf07ff5,
                tint: 0x3c2236,
                text: None,
            },
            Self::Forest => Palette {
                actual: 0x8fd694,
                plan: 0x7fb2c9,
                fatigue: 0xe39ac0,
                muted: 0xb5c4b1,
                edge: 0x4f6152,
                easy: 0xc3e88d,
                hard: 0xf07178,
                orange: 0xf6a564,
                yellow: 0xe8d77a,
                z1: 0x6cbfb0,
                z7: 0xb48ead,
                white: 0xeef5ea,
                accent: 0xd291e8,
                tint: 0x2e2639,
                text: None,
            },
            Self::Neon => Palette {
                actual: 0x00e5ff,
                plan: 0x5c7cff,
                fatigue: 0xff2bd6,
                muted: 0xb0b0c8,
                edge: 0x4b4b66,
                easy: 0x39ff88,
                hard: 0xff3860,
                orange: 0xff9500,
                yellow: 0xffee00,
                z1: 0x00c2a8,
                z7: 0xb026ff,
                white: 0xffffff,
                accent: 0xff5fe0,
                tint: 0x3d1444,
                text: None,
            },
            Self::Sorbet => Palette {
                actual: 0x9ad7e8,
                plan: 0xb3c0f5,
                fatigue: 0xf5b0d3,
                muted: 0xcfc6d4,
                edge: 0x6f6577,
                easy: 0xbde8a8,
                hard: 0xf5a3a3,
                orange: 0xf8c8a0,
                yellow: 0xf6e8a6,
                z1: 0xa6dcd3,
                z7: 0xd7b3f5,
                white: 0xfdf8ff,
                accent: 0xff9ed2,
                tint: 0x3d2b3f,
                text: Some(0xece4ef),
            },
            Self::Lavender => Palette {
                actual: 0xc3b8ff,
                plan: 0x9cc9f5,
                fatigue: 0xf2b5d4,
                muted: 0xc9c2dc,
                edge: 0x645f7a,
                easy: 0xb8e3c4,
                hard: 0xf3a6b4,
                orange: 0xf5c9a6,
                yellow: 0xefe3ad,
                z1: 0xa9d6dc,
                z7: 0xd0b0f0,
                white: 0xf7f4ff,
                accent: 0xf0a6ff,
                tint: 0x34284a,
                text: Some(0xe8e3f5),
            },
            Self::Mint => Palette {
                actual: 0x9fe6cf,
                plan: 0xa8c8f0,
                fatigue: 0xf3b2c8,
                muted: 0xc3d6cf,
                edge: 0x5c6e68,
                easy: 0xc6eca8,
                hard: 0xf4a7a7,
                orange: 0xf6c79e,
                yellow: 0xefe8a8,
                z1: 0x9fd8e0,
                z7: 0xcdb4ef,
                white: 0xf5fffb,
                accent: 0xe6a0f0,
                tint: 0x2f2a3c,
                text: Some(0xe4efea),
            },
        })
    }

    /// Classic role colour to this theme's colour.
    fn roles(&self) -> Vec<(Color, Color)> {
        let Some(p) = self.palette() else {
            return Vec::new();
        };
        vec![
            (ACTUAL, rgb(p.actual)),
            (PLAN, rgb(p.plan)),
            (FATIGUE, rgb(p.fatigue)),
            (MUTED, rgb(p.muted)),
            (EDGE, rgb(p.edge)),
            (EASY, rgb(p.easy)),
            (HARD, rgb(p.hard)),
            (ORANGE, rgb(p.orange)),
            (ZONES[2], rgb(p.yellow)),
            (ZONES[0], rgb(p.z1)),
            (ZONES[6], rgb(p.z7)),
            (Color::White, rgb(p.white)),
            (ACTUAL_DIM, dim(p.actual, 0.45)),
            (PLAN_DIM, dim(p.plan, 0.4)),
            (FATIGUE_DIM, dim(p.fatigue, 0.45)),
            (FORM_DIM, dim(p.white, 0.5)),
            (ACCENT, rgb(p.accent)),
            (TINT, rgb(p.tint)),
        ]
    }

    pub fn apply(self, buf: &mut Buffer) {
        let roles = self.roles();
        if roles.is_empty() {
            return;
        }
        let text = self.palette().and_then(|p| p.text).map(rgb);
        let map = |color: Color| {
            roles
                .iter()
                .find(|(from, _)| *from == color)
                .map_or(color, |&(_, to)| to)
        };
        for cell in &mut buf.content {
            cell.fg = match (cell.fg, text) {
                (Color::Reset, Some(text)) => text,
                (fg, _) => map(fg),
            };
            cell.bg = map(cell.bg);
        }
    }
}

/// Unknown names fall back to the default rather than discarding the other settings.
impl<'de> Deserialize<'de> for Theme {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let name = String::deserialize(deserializer)?;
        Ok(Self::ALL
            .into_iter()
            .find(|t| t.name() == name)
            .unwrap_or_default())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ratatui::layout::Rect;

    #[test]
    fn themes_cycle_and_round_trip_by_name() {
        let mut theme = Theme::default();
        for expected in Theme::ALL.iter().cycle().skip(1).take(Theme::ALL.len()) {
            theme = theme.next();
            assert_eq!(theme, *expected);
            let json = serde_json::to_string(&theme).unwrap();
            assert_eq!(json, format!("\"{}\"", theme.name()));
            assert_eq!(serde_json::from_str::<Theme>(&json).unwrap(), theme);
        }
        assert_eq!(
            serde_json::from_str::<Theme>("\"gone\"").unwrap(),
            Theme::Classic
        );
    }

    #[test]
    fn every_theme_maps_each_role_to_its_own_colour() {
        for theme in &Theme::ALL[1..] {
            let roles = theme.roles();
            for (i, role) in roles.iter().enumerate() {
                let clash = roles[i + 1..].iter().any(|other| other.1 == role.1);
                assert!(!clash, "{}: {:?} shares a colour", theme.name(), role.0);
            }
            let accent = roles.iter().find(|r| r.0 == ACCENT).unwrap().1;
            let Color::Rgb(r, g, b) = accent else {
                panic!()
            };
            assert!(
                r > g && b > g,
                "{}: accent should be pink or purple",
                theme.name()
            );
        }
    }

    #[test]
    fn apply_remaps_roles_and_leaves_classic_alone() {
        let mut buf = Buffer::empty(Rect::new(0, 0, 3, 1));
        buf[(0, 0)].set_fg(ACTUAL);
        buf[(1, 0)].set_bg(TINT);
        let classic = buf.clone();
        Theme::Classic.apply(&mut buf);
        assert_eq!(buf, classic);
        Theme::Sorbet.apply(&mut buf);
        assert_eq!(buf[(0, 0)].fg, rgb(0x9ad7e8));
        assert_eq!(buf[(1, 0)].bg, rgb(0x3d2b3f));
        assert_eq!(
            buf[(2, 0)].fg,
            rgb(0xece4ef),
            "pastel themes soften plain text"
        );
        assert_eq!(buf[(2, 0)].bg, Color::Reset);
    }
}
