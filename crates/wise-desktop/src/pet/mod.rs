//! The desktop pet: a small robot that stands on the desktop and acts out what Wise is doing.
//!
//! It is a second process (`wise --pet`), started and stopped by the main window. That keeps the
//! main window an ordinary app, and lets the pet alone run through X11: a native Wayland window
//! may neither choose its place nor stay on top, an X11 one (XWayland on GNOME and KDE) may.
//! Wise writes one JSON line per change to the pet's input; the pet answers with one word when it
//! is clicked. When Wise ends, the input closes and the pet leaves with it.
mod host;
pub mod sprite;
mod watch;
mod window;
#[cfg(target_os = "linux")]
mod x11;
pub use host::{Host, Reply};
pub use watch::Watch;
pub use window::run;

use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// What the robot is acting out.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mood {
    Idle,
    Sleeping,
    Working,
    /// An approval is open.
    Waiting,
    /// A notice that is neither good nor bad.
    Alert,
    Happy,
    Sad,
    Held,
}

impl Mood {
    pub const ALL: [Mood; 8] = [
        Mood::Idle,
        Mood::Sleeping,
        Mood::Working,
        Mood::Waiting,
        Mood::Alert,
        Mood::Happy,
        Mood::Sad,
        Mood::Held,
    ];
    fn name(self) -> &'static str {
        match self {
            Mood::Idle => "idle",
            Mood::Sleeping => "sleeping",
            Mood::Working => "working",
            Mood::Waiting => "waiting",
            Mood::Alert => "alert",
            Mood::Happy => "happy",
            Mood::Sad => "sad",
            Mood::Held => "held",
        }
    }
    fn parse(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|m| m.name() == name)
    }
}

/// The theme's colours, as the pet and its speech bubble use them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Colors {
    pub main: [u8; 3],
    pub second: [u8; 3],
    /// Outlines, and the bubble's background.
    pub ink: [u8; 3],
    /// The bubble's text.
    pub text: [u8; 3],
}

impl Default for Colors {
    fn default() -> Self {
        Self {
            main: [0x22, 0xd3, 0xc5],
            second: [0xff, 0xb5, 0x2e],
            ink: [0x06, 0x17, 0x1a],
            text: [0xec, 0xf7, 0xf5],
        }
    }
}

/// Something that just happened, told once.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Note {
    pub id: String,
    pub mood: Mood,
    pub text: String,
}

/// Everything the pet needs to know, sent whole on every change.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct State {
    pub mood: Mood,
    /// What it says when the mood starts, and when the pointer rests on it.
    pub say: String,
    pub note: Option<Note>,
    /// Stay on screen when there is nothing to tell.
    pub stay: bool,
    pub colors: Colors,
}

impl Default for State {
    fn default() -> Self {
        Self {
            mood: Mood::Idle,
            say: String::new(),
            note: None,
            stay: true,
            colors: Colors::default(),
        }
    }
}

impl State {
    fn to_line(&self) -> String {
        let c = &self.colors;
        json!({
            "mood": self.mood.name(),
            "say": self.say,
            "note": self.note.as_ref().map(|n| json!([n.id, n.mood.name(), n.text])),
            "stay": self.stay,
            "colors": [c.main, c.second, c.ink, c.text],
        })
        .to_string()
    }
    /// `None` for a line that is not a state; the pet then keeps the last one.
    fn from_line(line: &str) -> Option<Self> {
        let v: Value = serde_json::from_str(line).ok()?;
        let text = |v: &Value| v.as_str().map(str::to_owned);
        let color = |i: usize| -> Option<[u8; 3]> {
            serde_json::from_value(v["colors"].get(i)?.clone()).ok()
        };
        Some(Self {
            mood: Mood::parse(v["mood"].as_str()?)?,
            say: text(&v["say"])?,
            note: match &v["note"] {
                Value::Null => None,
                n => Some(Note {
                    id: text(&n[0])?,
                    mood: Mood::parse(n[1].as_str()?)?,
                    text: text(&n[2])?,
                }),
            },
            stay: v["stay"].as_bool()?,
            colors: Colors {
                main: color(0)?,
                second: color(1)?,
                ink: color(2)?,
                text: color(3)?,
            },
        })
    }
}

/// Where the pet was left standing, beside the database.
pub fn place_file(root: &Path) -> PathBuf {
    root.join("pet.json")
}

/// Cuts long text at a word, for a bubble of a few lines.
pub fn short(text: &str, limit: usize) -> String {
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() <= limit {
        return text;
    }
    let cut: String = text.chars().take(limit - 1).collect();
    let end = cut.rfind(' ').filter(|i| *i > cut.len() / 2);
    format!("{}…", &cut[..end.unwrap_or(cut.len())])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_survives_the_trip_to_the_pet_and_a_broken_line_is_ignored() {
        let state = State {
            mood: Mood::Working,
            say: "Working on \"Fix login\"\nand more".into(),
            note: Some(Note {
                id: "7".into(),
                mood: Mood::Happy,
                text: "پایان کار".into(),
            }),
            stay: false,
            colors: Colors::default(),
        };
        let line = state.to_line();
        assert!(!line.contains('\n'), "one state is one line");
        assert_eq!(State::from_line(&line), Some(state));
        for broken in ["", "{}", "hello", r#"{"mood":"flying","say":""}"#] {
            assert_eq!(State::from_line(broken), None);
        }
    }

    #[test]
    fn long_text_is_cut_at_a_word() {
        assert_eq!(short("  one\n two ", 20), "one two");
        assert_eq!(short("one two three four", 12), "one two…");
        assert_eq!(short("سلام دنیا خوبی", 10).chars().last(), Some('…'));
    }
}
