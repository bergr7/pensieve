//! Aiven theme: cool charcoal, one red accent used only in small spans.
//! Truecolor when the terminal supports it, hand-mapped 256-color otherwise
//! (nearest-match drifts the red pink, so indices are pinned by hand).

use ratatui::style::{Color, Modifier, Style};

#[derive(Debug, Clone, Copy)]
pub struct Theme {
    pub bg: Color,
    pub surface: Color,
    pub border: Color,
    pub border_dim: Color,
    pub text: Color,
    pub text_dim: Color,
    pub text_faint: Color,
    pub accent: Color,
    pub accent_dim: Color,
    pub green: Color,
    pub amber: Color,
}

pub const TRUECOLOR: Theme = Theme {
    bg: Color::Rgb(0x16, 0x18, 0x1d),
    surface: Color::Rgb(0x1b, 0x1e, 0x24),
    border: Color::Rgb(0x2c, 0x2f, 0x36),
    border_dim: Color::Rgb(0x23, 0x26, 0x2c),
    text: Color::Rgb(0xd6, 0xd9, 0xde),
    text_dim: Color::Rgb(0x6b, 0x70, 0x78),
    text_faint: Color::Rgb(0x45, 0x4a, 0x52),
    accent: Color::Rgb(0xff, 0x35, 0x54),
    accent_dim: Color::Rgb(0xa3, 0x37, 0x4a),
    green: Color::Rgb(0x5f, 0xb9, 0x8a),
    amber: Color::Rgb(0xe8, 0xb6, 0x4c),
};

/// Hand-mapped xterm-256 fallback. The accent is pinned to 197 (deep pink-red)
/// rather than nearest-matched.
pub const INDEXED: Theme = Theme {
    bg: Color::Indexed(233),
    surface: Color::Indexed(234),
    border: Color::Indexed(236),
    border_dim: Color::Indexed(235),
    text: Color::Indexed(253),
    text_dim: Color::Indexed(243),
    text_faint: Color::Indexed(238),
    accent: Color::Indexed(197),
    accent_dim: Color::Indexed(131),
    green: Color::Indexed(72),
    amber: Color::Indexed(179),
};

pub fn supports_truecolor(colorterm: Option<&str>) -> bool {
    matches!(colorterm, Some(v) if v.contains("truecolor") || v.contains("24bit"))
}

impl Theme {
    pub fn detect() -> Theme {
        let colorterm = std::env::var("COLORTERM").ok();
        if supports_truecolor(colorterm.as_deref()) {
            TRUECOLOR
        } else {
            INDEXED
        }
    }

    pub fn base(&self) -> Style {
        Style::default().fg(self.text).bg(self.bg)
    }
    pub fn dim(&self) -> Style {
        Style::default().fg(self.text_dim)
    }
    pub fn faint(&self) -> Style {
        Style::default().fg(self.text_faint)
    }
    pub fn accent(&self) -> Style {
        Style::default().fg(self.accent)
    }
    pub fn green(&self) -> Style {
        Style::default().fg(self.green)
    }
    pub fn amber(&self) -> Style {
        Style::default().fg(self.amber)
    }
    pub fn bold(&self) -> Style {
        Style::default().fg(self.text).add_modifier(Modifier::BOLD)
    }
}

pub const SPINNER: &[&str] = &["⠋", "⠙", "⠹", "⠸", "⠼", "⠴", "⠦", "⠧", "⠇", "⠏"];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truecolor_detection() {
        assert!(supports_truecolor(Some("truecolor")));
        assert!(supports_truecolor(Some("24bit")));
        assert!(!supports_truecolor(Some("256")));
        assert!(!supports_truecolor(None));
    }

    #[test]
    fn accent_is_pinned_not_matched() {
        assert_eq!(INDEXED.accent, Color::Indexed(197));
    }
}
