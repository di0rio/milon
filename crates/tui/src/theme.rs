//! Every colour, mark and distance of the interface. Nothing else may name a colour.

use ratatui::style::{Color, Modifier, Style};

/// Styles by role. `text` is the terminal's own colour, so milon fits any editor theme.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Theme {
    pub text: Style,
    /// The one line that says how the run went.
    pub heading: Style,
    /// Secondary facts: durations, counts, hints, skipped tests.
    pub muted: Style,
    /// Rules and other lines that carry no information.
    pub line: Style,
    /// A passing test, and nothing else.
    pub passed: Style,
    /// A failing test, and nothing else.
    pub failed: Style,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Background {
    Dark,
    Light,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Colors {
    True,
    Indexed,
    None,
}

impl Colors {
    /// `var` reads an environment variable.
    pub fn detect(var: impl Fn(&str) -> Option<String>) -> Self {
        // https://no-color.org: any value counts, except an empty one.
        if var("NO_COLOR").is_some_and(|value| !value.is_empty()) {
            return Self::None;
        }
        match var("COLORTERM").as_deref() {
            Some("truecolor" | "24bit") => Self::True,
            _ => Self::Indexed,
        }
    }
}

impl Theme {
    pub fn new(background: Background, colors: Colors) -> Self {
        let pick = |rgb: u32, index: u8| match colors {
            Colors::True => Style::new().fg(Color::from_u32(rgb)),
            Colors::Indexed => Style::new().fg(Color::Indexed(index)),
            Colors::None => Style::new(),
        };
        let (muted, line, passed, failed) = match background {
            Background::Dark => (
                pick(0x9A9A9A, 247),
                pick(0x4A4A4A, 239),
                pick(0xC6F432, 191),
                pick(0xFF6369, 203),
            ),
            // Lime cannot be read on white.
            Background::Light => (
                pick(0x666666, 241),
                pick(0xC8C8C8, 251),
                pick(0x4F6B00, 58),
                pick(0xC4262E, 160),
            ),
        };
        Self {
            text: Style::new(),
            heading: Style::new().add_modifier(Modifier::BOLD),
            muted,
            line,
            passed,
            failed,
        }
    }
}

/// Marks are one column wide and always go with a colour, never the colour alone.
pub mod mark {
    pub const PASSED: &str = "✓";
    pub const FAILED: &str = "✗";
    pub const SKIPPED: &str = "-";
    /// Passed only after a retry.
    pub const FLAKY: &str = "~";
    pub const QUEUED: &str = "·";
    pub const SELECTED: &str = "▌";
    pub const PROMPT: &str = "›";
    pub const RUNNING: [&str; 4] = ["◐", "◓", "◑", "◒"];
}

/// Distances in terminal cells.
pub mod space {
    /// Left column of every row: the selection mark, then one empty cell.
    pub const GUTTER: u16 = 2;
    /// Longer lines are hard to follow, so wide terminals keep empty space on the right.
    pub const MAX_WIDTH: u16 = 100;
    /// Below this width, rows drop the duration and keep the path.
    pub const COMPACT_WIDTH: u16 = 60;
    /// The live area never takes more, so earlier output stays in sight in an editor panel.
    pub const MAX_LIVE_HEIGHT: u16 = 12;
    /// From this size on, the list fills the terminal and shows the selected result next to it.
    pub const WIDE: (u16, u16) = (100, 30);
    /// The list in that view, at most. It only names what the result next to it explains.
    pub const LIST_WIDTH: u16 = 56;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn detect(vars: &[(&str, &str)]) -> Colors {
        Colors::detect(|name| {
            vars.iter()
                .find(|(key, _)| *key == name)
                .map(|(_, value)| (*value).to_owned())
        })
    }

    fn luminance(color: Color) -> f64 {
        let Color::Rgb(r, g, b) = color else {
            panic!("expected an RGB colour, got {color}")
        };
        let [r, g, b] = [r, g, b].map(|channel| {
            let c = f64::from(channel) / 255.0;
            if c <= 0.04045 {
                c / 12.92
            } else {
                ((c + 0.055) / 1.055).powf(2.4)
            }
        });
        0.2126 * r + 0.7152 * g + 0.0722 * b
    }

    #[test]
    fn no_color_wins_over_truecolor() {
        assert_eq!(
            detect(&[("NO_COLOR", "1"), ("COLORTERM", "truecolor")]),
            Colors::None
        );
        assert_eq!(
            detect(&[("NO_COLOR", ""), ("COLORTERM", "truecolor")]),
            Colors::True
        );
        assert_eq!(detect(&[]), Colors::Indexed);
    }

    #[test]
    fn readable_colours_reach_wcag_aa() {
        // 0x1F1F1F is the VS Code dark ground, lighter than most and so the hard case.
        for (background, ground) in [(Background::Dark, 0x1F1F1F), (Background::Light, 0xFFFFFF)] {
            let theme = Theme::new(background, Colors::True);
            let ground = luminance(Color::from_u32(ground));
            for style in [theme.muted, theme.passed, theme.failed] {
                let color = luminance(style.fg.unwrap());
                let ratio = (color.max(ground) + 0.05) / (color.min(ground) + 0.05);
                assert!(ratio >= 4.5, "{style:?} on {background:?}: {ratio:.1}");
            }
        }
    }
}
