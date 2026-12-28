//! Colours and glyphs, with monochrome (`NO_COLOR`) and ASCII fallbacks.

use ratatui::style::{Color, Modifier, Style};
use ratatui::symbols::border;

use crate::follow::{FollowEvent, Kind, State};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Theme {
    pub color: bool,
    pub ascii: bool,
}

const ASCII_BORDER: border::Set = border::Set {
    top_left: "+",
    top_right: "+",
    bottom_left: "+",
    bottom_right: "+",
    vertical_left: "|",
    vertical_right: "|",
    horizontal_top: "-",
    horizontal_bottom: "-",
};

/// Whether the locale says UTF-8 (unset counts as yes: most terminals are).
pub fn utf8_locale() -> bool {
    let var = ["LC_ALL", "LC_CTYPE", "LANG"]
        .iter()
        .find_map(|k| std::env::var(k).ok().filter(|v| !v.is_empty()));
    match var {
        Some(v) => {
            let v = v.to_lowercase();
            v.contains("utf-8") || v.contains("utf8")
        }
        None => true,
    }
}

impl Theme {
    pub fn glyph(&self, event: &FollowEvent) -> &'static str {
        let (u, a) = match event.state {
            State::Ok => ("✓", "+"),
            State::Failed => ("✗", "x"),
            State::Running if event.kind == Kind::Pipeline => ("◐", ">"),
            State::Running => ("▶", ">"),
            State::Pending => ("◌", "."),
            State::Canceled => ("⊘", "-"),
            State::Info => match event.kind {
                Kind::Comment => ("»", "\""),
                Kind::Push => ("↑", "^"),
                Kind::Deploy => ("⇪", "D"),
                Kind::Mr | Kind::Issue => ("●", "*"),
                _ => ("·", "."),
            },
        };
        if self.ascii { a } else { u }
    }

    /// The glyph of a CI state (job tabs, popups).
    pub fn state_glyph(&self, state: State) -> &'static str {
        let (u, a) = match state {
            State::Ok => ("✓", "+"),
            State::Failed => ("✗", "x"),
            State::Running => ("▶", ">"),
            State::Pending => ("◌", "."),
            State::Canceled => ("⊘", "-"),
            State::Info => ("·", "."),
        };
        if self.ascii { a } else { u }
    }

    /// Unicode key and arrow symbols, or ASCII words.
    pub fn symbol(&self, text: &str) -> String {
        if !self.ascii {
            return text.to_string();
        }
        text.replace('␣', "Space")
            .replace('⏎', "Enter")
            .replace("↑↓", "j/k")
            .replace('⇡', "^")
            .replace('⇣', "v")
            .replace('⏸', "||")
            .replace('●', "*")
            .replace('→', "->")
            .replace('·', "-")
            .replace('…', "...")
            .replace('▏', "_")
            .replace('⚠', "!")
            .replace('✗', "x")
    }

    pub fn chip(&self, on: bool) -> &'static str {
        match (on, self.ascii) {
            (true, false) => "●",
            (false, false) => "○",
            (true, true) => "*",
            (false, true) => "-",
        }
    }

    pub fn border(&self) -> border::Set<'static> {
        if self.ascii {
            ASCII_BORDER
        } else {
            border::ROUNDED
        }
    }

    fn foreground(&self, color: Color) -> Style {
        if self.color {
            Style::new().fg(color)
        } else {
            Style::new()
        }
    }

    pub fn state(&self, state: State) -> Style {
        match state {
            State::Failed if !self.color => Style::new().add_modifier(Modifier::BOLD),
            State::Failed => self.foreground(Color::Red),
            State::Ok => self.foreground(Color::Green),
            State::Running | State::Pending => self.foreground(Color::Yellow),
            State::Canceled => self.dim(),
            State::Info => Style::new(),
        }
    }

    pub fn kind(&self, kind: Kind) -> Style {
        match kind {
            Kind::Mr => self.foreground(Color::Magenta),
            Kind::Issue => self.foreground(Color::Blue),
            Kind::Comment => self.foreground(Color::Cyan),
            Kind::Push => self.dim(),
            _ => Style::new(),
        }
    }

    /// The style of a whole row: CI rows by state, others by kind.
    pub fn row(&self, event: &FollowEvent) -> Style {
        match event.state {
            State::Info => self.kind(event.kind),
            s => self.state(s),
        }
    }

    pub fn selected(&self) -> Style {
        if self.color {
            Style::new()
                .bg(Color::DarkGray)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::REVERSED)
        }
    }

    pub fn dim(&self) -> Style {
        Style::new().add_modifier(Modifier::DIM)
    }

    pub fn accent(&self) -> Style {
        if self.color {
            Style::new().fg(Color::Cyan).add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD)
        }
    }

    pub fn label(&self) -> Style {
        if self.color {
            Style::new()
                .fg(Color::Black)
                .bg(Color::Yellow)
                .add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        }
    }

    pub fn danger(&self) -> Style {
        if self.color {
            Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)
        } else {
            Style::new().add_modifier(Modifier::BOLD | Modifier::UNDERLINED)
        }
    }
}
