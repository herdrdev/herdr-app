//! Cursor CLI does not send OSC 7501. The terminal app still lists it by
//! reading the screen (`herdr` `src/detect/manifests/cursor.toml`). These are
//! those rules, used only when a pane's program is Cursor and nothing has
//! reported. A real report always wins over this.

use regex::Regex;
use std::sync::OnceLock;

/// Whether a pane with this program and report should take a status from its
/// screen. Only an unreported Cursor pane: Claude, Codex, Droid and
/// Antigravity already speak OSC 7501, and a report is never replaced.
pub fn applies(program_key: &str, reported: Option<&str>) -> bool {
    reported.is_none() && program_key == "cursor"
}

/// `working`, `blocked` or `idle` for a Cursor screen, top to bottom.
/// No matching rule means idle: the CLI is up and waiting for a prompt.
pub fn cursor(screen: &str) -> &'static str {
    if blocked(screen) {
        "blocked"
    } else if working(screen) {
        "working"
    } else {
        "idle"
    }
}

fn blocked(screen: &str) -> bool {
    let bottom = bottom_non_empty(screen, 8);
    let lower = bottom.to_lowercase();
    // write_file_approval: both phrases, plus one of the choices under them.
    if lower.contains("write to this file?")
        && lower.contains("proceed (y)")
        && (lower.contains("reject & propose changes")
            || lower.contains("esc or n or p")
            || lower.contains("add write("))
    {
        return true;
    }
    let recent = screen.to_lowercase();
    // approval_prompt: any one of these is the CLI waiting on the person.
    if recent.contains("waiting for approval")
        && recent.contains("run this command?")
        && (recent.contains("run (once) (y)") || recent.contains("skip (esc or n)"))
    {
        return true;
    }
    if recent.contains("(y) (enter)")
        || recent.contains("keep (n)")
        || recent.contains("skip (esc or n)")
    {
        return true;
    }
    screen
        .lines()
        .any(|line| allow_line().is_match(line) || run_line().is_match(line))
}

fn working(screen: &str) -> bool {
    let bottom = bottom_non_empty(screen, 6).to_lowercase();
    if bottom.contains("ctrl+c to stop") {
        return true;
    }
    if bottom_non_empty(screen, 5)
        .lines()
        .any(|line| background_task().is_match(line))
    {
        return true;
    }
    bottom_non_empty(screen, 8)
        .lines()
        .any(|line| spinner().is_match(line))
}

/// The last `count` non-empty lines, still in order, as one block.
fn bottom_non_empty(screen: &str, count: usize) -> &str {
    let lines: Vec<&str> = screen.lines().collect();
    let Some(start) = lines
        .iter()
        .enumerate()
        .rev()
        .filter(|(_, line)| !line.trim().is_empty())
        .take(count)
        .last()
        .map(|(i, _)| i)
    else {
        return "";
    };
    let offset: usize = lines[..start].iter().map(|line| line.len() + 1).sum();
    &screen[offset.min(screen.len())..]
}

fn allow_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^\s*allow .*\(y\)").expect("allow line"))
}

fn run_line() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)^\s*(?:→\s*)?run .*\(y\)").expect("run line"))
}

fn background_task() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)\b[1-9][0-9]*\s+background\s+tasks?\b").expect("background task")
    })
}

fn spinner() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"^\s*(?:⬡|⬢|[\u{2800}-\u{28FF}]+)\s+\p{Alphabetic}+\w*ing\b").expect("spinner")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_an_unreported_cursor_pane_uses_the_screen() {
        assert!(applies("cursor", None));
        assert!(!applies("cursor", Some("idle")));
        assert!(!applies("cursor", Some("working")));
        // Claude, Codex, Droid and Antigravity report on their own.
        for key in [
            "claude",
            "codex",
            "droid",
            "antigravity",
            "agy",
            "shell",
            "node",
        ] {
            assert!(!applies(key, None), "{key}");
            assert!(!applies(key, Some("working")), "{key}");
        }
    }

    #[test]
    fn a_cursor_screen_is_idle_working_or_blocked() {
        assert_eq!(cursor(""), "idle");
        assert_eq!(cursor("cursor-agent\nAdd a follow-up"), "idle");
        assert_eq!(cursor("planning\n  ctrl+c to stop"), "working");
        assert_eq!(cursor("PLANNING\n  Ctrl+C to stop"), "working");
        // The stop hint has to be in the last few non-empty lines, not old output.
        let scrolled = "ctrl+c to stop\none\ntwo\nthree\nfour\nfive\nsix";
        assert_eq!(cursor(scrolled), "idle");
        assert_eq!(cursor("  2 background tasks"), "working");
        assert_eq!(cursor("  \u{280B} Thinking"), "working");
        assert_eq!(cursor("  ⬡ Running"), "working");
        assert_eq!(cursor("nothing to see here"), "idle");

        let approval = "\nRun this command?\nrun (once) (y)\nskip (esc or n)\nwaiting for approval";
        assert_eq!(cursor(approval), "blocked");
        assert_eq!(cursor("  Allow git commit (y)"), "blocked");
        assert_eq!(cursor("→ Run tests (y)"), "blocked");
        assert_eq!(cursor("keep (n)"), "blocked");
        // An approval wins over a stop hint still on screen.
        assert_eq!(cursor("ctrl+c to stop\nskip (esc or n)"), "blocked");
        let write = "Write to this file?\nproceed (y)\nreject & propose changes";
        assert_eq!(cursor(write), "blocked");
    }
}
