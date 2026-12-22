//! Prints the design foundations in your own terminal.
//!
//! `cargo run -p milon-tui --example foundations [light]`

use milon_tui::theme::{Background, Colors, Theme, mark};
use ratatui::{
    style::{Color, Modifier, Style},
    text::{Line, Span},
};

fn main() {
    let light = std::env::args().any(|arg| arg == "light");
    let background = if light {
        Background::Light
    } else {
        Background::Dark
    };
    let colors = Colors::detect(|name| std::env::var(name).ok());
    for line in guide(&Theme::new(background, colors)) {
        print(&line);
    }
}

fn guide(t: &Theme) -> Vec<Line<'static>> {
    let s = Span::styled;
    let title = |text| Line::from(s(text, t.heading));
    let role = |name: &'static str, style, sample: &'static str, rule: &'static str| {
        Line::from(vec![
            s("  ", t.text),
            s(name, t.text),
            s(sample, style),
            s(rule, t.muted),
        ])
    };
    let bar = |on| s(if on { "▌ " } else { "  " }, t.text);
    let row = |selected,
               glyph: &'static str,
               style,
               path: &'static str,
               note: &'static str,
               rule: &'static str| {
        Line::from(vec![
            bar(selected),
            s(glyph, style),
            s(" ", t.text),
            s(path, t.text),
            s(note, t.muted),
            s(rule, t.muted),
        ])
    };

    vec![
        title("Colour"),
        role(
            "text     ",
            t.text,
            "agenda.test.ts  ",
            "your terminal's own colour",
        ),
        role("heading  ", t.heading, "2 failed        ", "one per view"),
        role(
            "muted    ",
            t.muted,
            "3 tests  87ms   ",
            "secondary facts and hints",
        ),
        role(
            "passed   ",
            t.passed,
            "✓ 41 passed     ",
            "only a passing test",
        ),
        role(
            "failed   ",
            t.failed,
            "✗ 2 failed      ",
            "only a failing test",
        ),
        role(
            "line     ",
            t.line,
            "──────────────  ",
            "decoration, never information",
        ),
        Line::default(),
        title("Row states"),
        row(
            false,
            mark::QUEUED,
            t.muted,
            "src/pet.test.ts     ",
            "              ",
            "  queued",
        ),
        row(
            false,
            mark::RUNNING[0],
            t.text,
            "src/pet.test.ts     ",
            "              ",
            "  running, same width",
        ),
        row(
            false,
            mark::PASSED,
            t.passed,
            "src/pet.test.ts     ",
            "12 tests  41ms",
            "  passed",
        ),
        row(
            false,
            mark::FLAKY,
            t.text,
            "src/login.test.ts   ",
            " 4 tests  95ms",
            "  passed after a retry",
        ),
        row(
            false,
            mark::SKIPPED,
            t.muted,
            "src/vacina.test.ts  ",
            " 1 test    9ms",
            "  skipped",
        ),
        row(
            false,
            mark::FAILED,
            t.failed,
            "src/agenda.test.ts  ",
            " 3 tests  87ms",
            "  failed",
        ),
        row(
            true,
            mark::FAILED,
            t.failed,
            "src/agenda.test.ts  ",
            " 3 tests  87ms",
            "  selected: only the bar",
        ),
        Line::default(),
        title("Input states"),
        Line::from(vec![
            bar(false),
            s("› ", t.muted),
            s("type to filter, / for commands", t.muted),
            s("  empty", t.muted),
        ]),
        Line::from(vec![
            bar(false),
            s("› ", t.text),
            s("agenda", t.text),
            s("▏", t.text),
            s("                       typing", t.muted),
        ]),
        Line::from(vec![
            bar(false),
            s("› ", t.text),
            s("agendx", t.text),
            s("▏", t.text),
            s(" no test matches", t.muted),
            s("       no result", t.muted),
        ]),
        Line::default(),
        title("Place, opens in the editor"),
        Line::from(vec![
            bar(false),
            s("crates/tui/src/theme.rs:8:12", t.text),
            s("  Ctrl or Cmd + click", t.muted),
        ]),
    ]
}

fn print(line: &Line) {
    for span in &line.spans {
        print!("{}{}\x1b[0m", ansi(span.style), span.content);
    }
    println!();
}

fn ansi(style: Style) -> String {
    let bold = if style.add_modifier.contains(Modifier::BOLD) {
        "\x1b[1m"
    } else {
        ""
    };
    let color = match style.fg {
        Some(Color::Rgb(r, g, b)) => format!("\x1b[38;2;{r};{g};{b}m"),
        Some(Color::Indexed(index)) => format!("\x1b[38;5;{index}m"),
        _ => String::new(),
    };
    format!("{bold}{color}")
}
