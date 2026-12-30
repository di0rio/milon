//! The terminal interface. The rules behind it are in `design/system.md`.

pub mod app;
pub mod theme;
mod view;

use std::{
    collections::HashMap,
    io::{self, stdout},
    path::Path,
    pin::pin,
    time::{Duration, Instant},
};

use app::{App, Effect, Screen};
use milon_core::{
    engine::{Engine, terminated},
    state::Phase,
};
use milon_protocol::{Command, Event, FileId, Status};
use ratatui::{
    DefaultTerminal, Terminal, TerminalOptions, Viewport,
    backend::{Backend, CrosstermBackend},
    crossterm::{
        event::{self, Event as Input, KeyEventKind},
        execute,
        terminal::{EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode},
    },
    text::{Line, Span},
};
use terminal_colorsaurus::{QueryOptions, ThemeMode, theme_mode};
use theme::{Background, Colors, Theme, mark, space};
use tokio::{sync::mpsc, time::sleep_until};
use view::Context;

const FRAME: Duration = Duration::from_millis(33);
const SPINNER: Duration = Duration::from_millis(120);

/// A test in an endless loop blocks its worker, and Vitest then waits for it forever.
const STOP_GRACE: Duration = Duration::from_secs(3);

/// When to say why milon did not end yet.
const SLOW_EXIT: Duration = Duration::from_secs(1);

/// Runs until the user leaves. `true` means that Ctrl-C or a signal ended it, not `/quit`.
/// `Err` is a message for the user.
///
/// `start` can be called again, to replace an engine that does not react.
pub async fn run(
    start: impl Fn() -> Result<Engine, String>,
    root: &Path,
    app: App,
    no_color: bool,
) -> Result<bool, String> {
    let engine = start()?;
    // Before raw mode and before the input thread, which would swallow the answer.
    let background = match theme_mode(QueryOptions::default()) {
        Ok(ThemeMode::Light) => Background::Light,
        // Most editor terminals are dark, and lime on an unknown ground still shows.
        Ok(ThemeMode::Dark) | Err(_) => Background::Dark,
    };
    let colors = if no_color {
        Colors::None
    } else {
        Colors::detect(|name| std::env::var(name).ok())
    };
    let theme = Theme::new(background, colors);

    let height = live_height().map_err(broken)?;
    let terminal = ratatui::try_init_with_options(inline(height)).map_err(broken)?;

    let mut session = Session {
        terminal,
        height,
        reader: None,
        history: vec![],
        theme,
        root,
        app,
        run_started: Instant::now(),
        file_started: HashMap::new(),
        stop_by: None,
        closing: false,
    };
    let result = session.run(engine, start).await;
    session.close();
    result
}

fn broken(error: io::Error) -> String {
    format!("cannot use this terminal: {error}. `milon run` prints plain text instead")
}

/// Some pseudo terminals report a size of zero, and nothing can be drawn there.
pub fn has_room() -> bool {
    ratatui::crossterm::terminal::size().is_ok_and(|(columns, rows)| columns > 0 && rows > 0)
}

/// Leaves at least one row of earlier output in sight.
fn live_height() -> io::Result<u16> {
    let (_, rows) = ratatui::crossterm::terminal::size()?;
    Ok(space::MAX_LIVE_HEIGHT.min(rows.saturating_sub(1)).max(1))
}

/// A long reason takes more than one row in a narrow panel.
fn insert_history<B: Backend>(terminal: &mut Terminal<B>, line: &Line) -> Result<(), B::Error> {
    let width = terminal.size()?.width;
    let lines = view::wrap(line, usize::from(width));
    // More than this would only be the end of a very long message.
    let rows = u16::try_from(lines.len()).unwrap_or(u16::MAX);
    terminal.insert_before(rows, |buffer| {
        for (y, line) in (0..rows).zip(&lines) {
            buffer.set_line(0, y, line, width);
        }
    })
}

fn inline(height: u16) -> TerminalOptions {
    TerminalOptions {
        viewport: Viewport::Inline(height),
    }
}

struct Session<'a> {
    terminal: DefaultTerminal,
    height: u16,
    /// Present while a view covers the whole terminal.
    reader: Option<DefaultTerminal>,
    /// Lines for the terminal history. They wait while a full screen view covers it.
    history: Vec<Line<'static>>,
    theme: Theme,
    root: &'a Path,
    app: App,
    run_started: Instant,
    file_started: HashMap<FileId, Instant>,
    /// When to replace the engine, if the current run is still not over.
    stop_by: Option<Instant>,
    /// What is drawn now stays in the terminal.
    closing: bool,
}

impl Session<'_> {
    async fn run(
        &mut self,
        mut engine: Engine,
        start: impl Fn() -> Result<Engine, String>,
    ) -> Result<bool, String> {
        let mut inputs = read_input();
        let mut terminated = pin!(terminated());
        let mut drawn = Instant::now();
        let mut changed = true;
        let mut leaving = false;
        let mut interrupted = false;
        let mut explain_at = None::<Instant>;
        loop {
            let still = matches!(self.app.run.phase, Phase::Finished { .. });
            let next_frame = drawn + if changed { FRAME } else { SPINNER };
            let stop_by = self.stop_by;
            let effect = tokio::select! {
                biased;
                () = async { sleep_until(stop_by.unwrap().into()).await }, if stop_by.is_some() => {
                    if leaving {
                        return Ok(interrupted);
                    }
                    self.stop_by = None;
                    engine = start()?;
                    self.app.on_forced_stop();
                    None
                }
                () = sleep_until(next_frame.into()), if changed || !still => {
                    self.draw().map_err(broken)?;
                    drawn = Instant::now();
                    changed = false;
                    continue;
                }
                () = &mut terminated => return Ok(true),
                () = async { sleep_until(explain_at.unwrap().into()).await }, if explain_at.is_some() => {
                    explain_at = None;
                    Some(Effect::Warn(milon_core::text::STILL_FINISHING.to_owned()))
                }
                input = inputs.recv() => match input {
                    Some(Input::Key(key)) if key.kind != KeyEventKind::Release => self.app.on_key(key),
                    // A resize needs a new frame, and nothing else.
                    Some(_) => None,
                    None => return Err("cannot read the keyboard".to_owned()),
                },
                event = engine.next_event() => match event {
                    Some(event) => self.on_event(event),
                    None if leaving => return Ok(interrupted),
                    None => return Err(self.engine_stopped()),
                },
            };
            changed = true;
            match effect {
                Some(Effect::Send(command)) => {
                    // Only on request: a slow test is not a stuck one.
                    if command == Command::Cancel {
                        self.stop_by
                            .get_or_insert_with(|| Instant::now() + STOP_GRACE);
                    }
                    // When this fails the engine is gone, and `next_event` says so after
                    // its last output, which explains why.
                    let _ = engine.send(&command).await;
                }
                Some(Effect::Warn(message)) => {
                    let line = Line::styled(format!("- {message}"), self.theme.muted);
                    // The large view keeps them until the end, and each save can say the same.
                    if self.history.last() != Some(&line) {
                        self.history.push(line);
                    }
                    self.app.set_note(message);
                }
                Some(Effect::Fail(message)) => return Err(message),
                Some(quit @ (Effect::Quit | Effect::Interrupt)) => {
                    interrupted |= quit == Effect::Interrupt;
                    if leaving {
                        return Ok(interrupted);
                    }
                    // The teardown of `globalSetup` can have containers to stop.
                    leaving = true;
                    explain_at = Some(Instant::now() + SLOW_EXIT);
                    engine.request_shutdown().await;
                }
                None => {}
            }
        }
    }

    fn on_event(&mut self, event: Event) -> Option<Effect> {
        match &event {
            Event::RunFinished { .. } => self.stop_by = None,
            Event::RunStarted { .. } => {
                // A long session would leave hundreds of them at the end.
                if !self.is_wide() {
                    self.remember_outcome();
                }
                self.run_started = Instant::now();
                self.file_started.clear();
            }
            Event::FileStarted { file } => {
                self.file_started.insert(file.clone(), Instant::now());
            }
            _ => {}
        }
        self.app.on_event(event)
    }

    fn draw(&mut self) -> io::Result<()> {
        // An editor can shrink its panel to nothing, and Ratatui loops forever when it
        // inserts history there. The next resize draws again.
        if !has_room() {
            return Ok(());
        }
        let wide = self.app.screen == Screen::List && self.is_wide();
        if self.app.screen == Screen::List && !wide {
            self.close_reader()?;
            // Ratatui cannot change the height of an inline viewport, so a new one takes
            // its place. Editor panels often start small and grow.
            let height = live_height()?;
            if height != self.height {
                self.terminal.clear()?;
                self.terminal =
                    Terminal::with_options(CrosstermBackend::new(stdout()), inline(height))?;
                self.height = height;
            }
            // The terminal can have another size since the last frame, and Ratatui would clear the
            // new lines when it notices that later.
            self.terminal.autoresize()?;
            for line in self.history.drain(..) {
                insert_history(&mut self.terminal, &line)?;
            }
        } else if self.reader.is_none() {
            // `close_reader` begins again here, whatever size the terminal has by then.
            self.terminal.autoresize()?;
            self.terminal.clear()?;
            let top = self.terminal.get_frame().area().as_position();
            self.terminal.set_cursor_position(top)?;
            execute!(stdout(), EnterAlternateScreen)?;
            let reader = Terminal::new(CrosstermBackend::new(stdout()))?;
            // Kept before anything else can fail, so that `close` knows where it is.
            self.reader.insert(reader).clear()?;
        }

        let running_for = self
            .file_started
            .iter()
            .map(|(file, start)| (file.clone(), start.elapsed()))
            .collect();
        let context = Context {
            theme: &self.theme,
            root: self.root,
            elapsed: self.run_started.elapsed(),
            running_for: &running_for,
        };
        let app = &mut self.app;
        match &mut self.reader {
            Some(reader) if wide => {
                reader.draw(|frame| view::wide(frame, app, &context))?;
            }
            Some(reader) => {
                let mut last = 0;
                reader.draw(|frame| last = view::reading(frame, app, &context))?;
                app.scroll = app.scroll.min(last);
            }
            None => {
                self.terminal
                    .draw(|frame| view::list(frame, app, &context))?;
            }
        }
        Ok(())
    }

    fn is_wide(&self) -> bool {
        let size = ratatui::crossterm::terminal::size();
        !self.closing && size.is_ok_and(|(columns, rows)| view::is_wide(columns, rows))
    }

    fn close_reader(&mut self) -> io::Result<()> {
        if self.reader.take().is_some() {
            execute!(stdout(), LeaveAlternateScreen)?;
            // The old one would notice a narrower terminal, and then Ratatui clears all of it,
            // with what was there before milon.
            self.height = live_height()?;
            self.terminal =
                Terminal::with_options(CrosstermBackend::new(stdout()), inline(self.height))?;
        }
        Ok(())
    }

    /// The header shows the last outcome, so it moves to the history only when replaced.
    fn remember_outcome(&mut self) {
        if self.app.run.run_total == 0 {
            return;
        }
        let (status, text) = self.app.outcome();
        let (glyph, style) = match status {
            Status::Passed => (mark::PASSED, self.theme.passed),
            Status::Failed => (mark::FAILED, self.theme.failed),
            Status::Skipped => (mark::SKIPPED, self.theme.muted),
        };
        self.history.push(Line::from(vec![
            Span::styled(glyph, style),
            Span::raw(" "),
            Span::styled(text, self.theme.muted),
        ]));
    }

    fn engine_stopped(&self) -> String {
        let logs = &self.app.run.logs;
        let last = &logs[logs.len().saturating_sub(10)..];
        format!("the test engine stopped\n{}", last.join("\n"))
            .trim_end()
            .to_owned()
    }

    /// Leaves the history and removes the live area. Nothing useful can be done on errors.
    fn close(mut self) {
        self.closing = true;
        self.remember_outcome();
        self.app.screen = Screen::List;
        // Before the cursor is placed, and even when `draw` cannot.
        let _ = self.close_reader();
        let _ = self.draw();
        let _ = self.terminal.clear();
        // The cursor was in the input. The shell prompt belongs where the live area began.
        let top = self.terminal.get_frame().area().as_position();
        let _ = self.terminal.set_cursor_position(top);
        // Not `ratatui::restore`: it always leaves the alternate screen, and terminals such
        // as tmux then jump back to where the cursor was when a view was last opened.
        let _ = disable_raw_mode();
        let _ = self.terminal.show_cursor();
    }
}

/// A thread, because reading the keyboard blocks. It wakes up often so that Ratatui can
/// ask the terminal for the cursor position in between, which reads the same stream.
fn read_input() -> mpsc::UnboundedReceiver<Input> {
    let (sender, receiver) = mpsc::unbounded_channel();
    std::thread::spawn(move || {
        while !sender.is_closed() {
            let input = match event::poll(Duration::from_millis(50)) {
                Ok(false) => continue,
                Ok(true) => event::read(),
                Err(error) => Err(error),
            };
            let Ok(input) = input else { return };
            if sender.send(input).is_err() {
                return;
            }
        }
    });
    receiver
}

#[cfg(test)]
mod tests {
    use ratatui::backend::TestBackend;

    use super::*;

    #[test]
    fn a_long_reason_is_not_cut_in_a_narrow_panel() {
        let mut terminal =
            Terminal::with_options(TestBackend::new(60, 8), inline(2)).expect("it has room");
        let text = "- This project runs with Vitest's own engine, because of onConsoleLog with the test as an argument.";
        insert_history(&mut terminal, &Line::raw(text)).expect("nothing can fail here");
        let buffer = terminal.backend().buffer();
        let rows: Vec<String> = (0..8)
            .map(|y| (0..60).map(|x| buffer[(x, y)].symbol()).collect())
            .collect();
        assert!(rows.concat().contains(text), "{rows:#?}");
    }
}
