//! What the interface knows and how it reacts. No terminal and no clock here.

use milon_core::{
    state::{Counts, FilePhase, FileState, Phase, RunState},
    text::{duration, file_name, plural},
};
use milon_protocol::{Command, Event, FileId, Outcome, Status, TestError, TestReport, Timings};
use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

#[derive(Debug, Default)]
pub struct App {
    pub run: RunState,
    /// What was asked on the command line. "Run all" means this, not the whole project.
    pub filters: Vec<String>,
    pub name_pattern: Option<String>,
    pub query: String,
    pub screen: Screen,
    /// `None` keeps the selection on the first row while results arrive.
    selected: Option<Key>,
    command: usize,
    /// What a replaced engine must run, so that it knows which files to watch.
    after_restart: Option<Vec<FileId>>,
    /// The last warning, for the view that covers the terminal history.
    pub note: Option<String>,
    /// A run ended after the note, so the next run is about something else.
    note_is_old: bool,
    /// First visible line of a full screen view. The view clamps it to its content.
    pub scroll: usize,
}

#[derive(Debug, Default, Clone, PartialEq)]
pub enum Screen {
    #[default]
    List,
    /// One file, or one test of it.
    Detail(Key),
    Slowest,
    Output,
}

/// Identifies a row. Rows move while tests run, so an index would jump.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Key {
    pub file: FileId,
    pub test: Option<String>,
}

#[derive(Debug, PartialEq)]
pub enum Effect {
    Send(Command),
    Warn(String),
    Fail(String),
    /// `/quit`.
    Quit,
    /// Ctrl-C. It leaves like `Quit`, and the exit code says that the user interrupted.
    Interrupt,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    All,
    Failed,
    Update,
    Slowest,
    Output,
    Stop,
    Quit,
}

pub const COMMANDS: [(&str, &str, Action); 7] = [
    ("all", "run every test again", Action::All),
    ("failed", "run the files that failed again", Action::Failed),
    (
        "slow",
        "see which files take the longest, and why",
        Action::Slowest,
    ),
    (
        "output",
        "read what was printed outside any test file",
        Action::Output,
    ),
    (
        "update",
        "write new snapshots and run again",
        Action::Update,
    ),
    ("stop", "stop the current run", Action::Stop),
    ("quit", "leave milon", Action::Quit),
];

impl App {
    pub fn new(filters: Vec<String>, name_pattern: Option<String>) -> Self {
        Self {
            filters,
            name_pattern,
            ..Self::default()
        }
    }

    pub fn on_event(&mut self, event: Event) -> Option<Effect> {
        self.run.apply(&event);
        match &event {
            Event::RunFinished { .. } => self.note_is_old = true,
            Event::RunStarted { .. } if self.note_is_old => self.note = None,
            _ => {}
        }
        match event {
            Event::Ready { .. } => match self.after_restart.take() {
                Some(files) => self.run_files(files),
                None => Some(self.run_all()),
            },
            Event::Warning { message } => Some(Effect::Warn(message)),
            Event::Fatal { message } => Some(Effect::Fail(message)),
            _ => None,
        }
    }

    pub fn set_note(&mut self, note: String) {
        self.note = Some(note);
        self.note_is_old = false;
    }

    /// The engine was replaced because the run did not end. Names the files to blame.
    pub fn on_forced_stop(&mut self) {
        let files = self.run.files.iter();
        let (stuck, others): (Vec<_>, Vec<_>) = files
            .map(|(id, file)| (id.clone(), file.phase))
            .partition(|(_, phase)| *phase == FilePhase::Running);
        self.after_restart = Some(others.into_iter().map(|(id, _)| id).collect());
        for (file, _) in stuck {
            self.run.apply(&Event::FileFinished {
                file,
                status: Status::Failed,
                errors: vec![TestError {
                    name: "Stopped".into(),
                    message: "did not stop. Look for an endless loop, then press Tab to run it"
                        .into(),
                    diff: None,
                    stack: vec![],
                }],
                timings: Timings::default(),
                obsolete: vec![],
            });
        }
        self.run.apply(&Event::RunFinished {
            outcome: Outcome::Failed,
            duration_ms: 0.0,
            errors: vec![],
        });
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Option<Effect> {
        // Windows sends AltGr as Ctrl and Alt, and some keyboards need it for `/`.
        if key.modifiers & (KeyModifiers::CONTROL | KeyModifiers::ALT) == KeyModifiers::CONTROL {
            return (key.code == KeyCode::Char('c')).then_some(Effect::Interrupt);
        }
        match self.screen {
            Screen::List => self.on_list_key(key.code),
            _ => self.on_reading_key(key.code),
        }
    }

    fn on_list_key(&mut self, key: KeyCode) -> Option<Effect> {
        match key {
            KeyCode::Char(c) => {
                self.query.push(c);
                self.reset_selection();
            }
            KeyCode::Backspace => {
                self.query.pop();
                self.reset_selection();
            }
            KeyCode::Esc => {
                self.query.clear();
                self.reset_selection();
            }
            KeyCode::Up => self.move_selection(-1),
            KeyCode::Down => self.move_selection(1),
            KeyCode::PageUp => self.move_selection(-7),
            KeyCode::PageDown => self.move_selection(7),
            KeyCode::Enter => {
                if let Some(commands) = self.commands() {
                    let action = commands.get(self.command)?.2;
                    self.query.clear();
                    self.reset_selection();
                    return self.act(action);
                }
                self.open(self.selected_key()?);
            }
            KeyCode::Tab if self.commands().is_none() => {
                return self.run_files(vec![self.selected_key()?.file]);
            }
            _ => {}
        }
        None
    }

    fn on_reading_key(&mut self, key: KeyCode) -> Option<Effect> {
        match key {
            KeyCode::Esc => self.screen = Screen::List,
            KeyCode::Up => self.scroll = self.scroll.saturating_sub(1),
            KeyCode::Down => self.scroll += 1,
            KeyCode::PageUp => self.scroll = self.scroll.saturating_sub(10),
            KeyCode::PageDown | KeyCode::Char(' ') => self.scroll += 10,
            KeyCode::Home => self.scroll = 0,
            KeyCode::Left | KeyCode::Right => {
                if let Screen::Detail(current) = &self.screen {
                    let failures = self.failures();
                    let step = if key == KeyCode::Left { -1 } else { 1 };
                    let at = failures.iter().position(|key| key == current);
                    if let Some(next) = neighbour(at, step, failures.len()) {
                        self.selected = Some(failures[next].clone());
                        self.open(failures[next].clone());
                    }
                }
            }
            KeyCode::Tab => {
                if let Screen::Detail(key) = &self.screen {
                    return self.run_files(vec![key.file.clone()]);
                }
            }
            _ => {}
        }
        None
    }

    fn act(&mut self, action: Action) -> Option<Effect> {
        match action {
            Action::All => Some(self.run_all()),
            Action::Failed => {
                let failed = FilePhase::Finished(Status::Failed);
                let files = self.run.files.iter();
                self.run_files(
                    files
                        .filter(|(id, file)| self.phase(id, file) == failed)
                        .map(|(id, _)| id.clone())
                        .collect(),
                )
            }
            Action::Update => Some(Effect::Send(Command::UpdateSnapshots)),
            Action::Stop => {
                (self.run.phase == Phase::Running).then_some(Effect::Send(Command::Cancel))
            }
            Action::Slowest => {
                self.show(Screen::Slowest);
                None
            }
            Action::Output => {
                self.show(Screen::Output);
                None
            }
            Action::Quit => Some(Effect::Quit),
        }
    }

    fn run_all(&self) -> Effect {
        Effect::Send(Command::Run {
            files: vec![],
            filters: self.filters.clone(),
            changed: None,
            name_pattern: self.name_pattern.clone(),
            update: false,
        })
    }

    /// An empty list would mean "every file" to the engine.
    fn run_files(&self, mut files: Vec<FileId>) -> Option<Effect> {
        if files.is_empty() {
            return None;
        }
        if self.run.phase == Phase::Running {
            // This command ends the current run, which still owes these results.
            let owed: Vec<_> = self
                .run
                .unfinished()
                .filter(|id| !files.contains(id))
                .cloned()
                .collect();
            files.extend(owed);
        }
        Some(Effect::Send(Command::Run {
            files,
            filters: self.filters.clone(),
            changed: None,
            name_pattern: self.name_pattern.clone(),
            update: false,
        }))
    }

    fn open(&mut self, key: Key) {
        self.show(Screen::Detail(key));
    }

    fn show(&mut self, screen: Screen) {
        self.scroll = 0;
        self.screen = screen;
    }

    /// The commands that match the query, or `None` when it is a filter.
    pub fn commands(&self) -> Option<Vec<&'static (&'static str, &'static str, Action)>> {
        let typed = self.query.strip_prefix('/')?;
        Some(
            COMMANDS
                .iter()
                .filter(|(name, ..)| name.starts_with(typed))
                .collect(),
        )
    }

    pub fn selected_command(&self) -> usize {
        self.command
    }

    /// Rows in display order: what broke, what runs, what waits, what is fine.
    pub fn rows(&self) -> Vec<Key> {
        let query = self.query.to_lowercase();
        let matches = |text: &str| text.to_lowercase().contains(&query);
        let mut files: Vec<_> = self.run.files.iter().collect();
        files.sort_by_key(|(id, file)| match self.phase(id, file) {
            FilePhase::Finished(Status::Failed) => 0,
            FilePhase::Running => 1,
            FilePhase::Queued => 2,
            FilePhase::Finished(Status::Passed) => 3,
            FilePhase::Finished(Status::Skipped) => 4,
        });

        let mut rows = Vec::new();
        for (id, file) in files {
            let file_matches = matches(&file_name(id));
            let tests: Vec<_> = file
                .tests
                .iter()
                .filter(|test| {
                    let failed = test.status == Status::Failed;
                    let named = !query.is_empty() && matches(&test_name(test));
                    named || (failed && file_matches)
                })
                .map(|test| Key {
                    file: id.clone(),
                    test: Some(test.id.clone()),
                })
                .collect();
            if file_matches || !tests.is_empty() {
                rows.push(Key {
                    file: id.clone(),
                    test: None,
                });
                rows.extend(tests);
            }
        }
        rows
    }

    /// The selected row, or the first one when it is gone.
    pub fn selected_index(&self, rows: &[Key]) -> usize {
        self.selected
            .as_ref()
            .and_then(|key| rows.iter().position(|row| row == key))
            .unwrap_or(0)
    }

    pub fn selected_key(&self) -> Option<Key> {
        let mut rows = self.rows();
        let index = self.selected_index(&rows);
        (index < rows.len()).then(|| rows.swap_remove(index))
    }

    fn move_selection(&mut self, step: isize) {
        if let Some(commands) = self.commands() {
            let last = commands.len().saturating_sub(1);
            self.command = self.command.saturating_add_signed(step).min(last);
            return;
        }
        let rows = self.rows();
        let index = self
            .selected_index(&rows)
            .saturating_add_signed(step)
            .min(rows.len().saturating_sub(1));
        self.selected = rows.into_iter().nth(index);
    }

    fn reset_selection(&mut self) {
        self.selected = None;
        self.command = 0;
    }

    /// Every failing test, and every file that failed without one.
    pub fn failures(&self) -> Vec<Key> {
        let mut failures = Vec::new();
        for (id, file) in &self.run.files {
            if file.phase != FilePhase::Finished(Status::Failed) {
                continue;
            }
            let before = failures.len();
            failures.extend(file.failed_tests().map(|test| Key {
                file: id.clone(),
                test: Some(test.id.clone()),
            }));
            if failures.len() == before {
                failures.push(Key {
                    file: id.clone(),
                    test: None,
                });
            }
        }
        failures
    }

    /// Failing tests, and files that failed without one.
    pub fn failure_count(&self) -> usize {
        self.failures().len()
    }

    /// The errors thrown outside any test while this file was running.
    pub fn unhandled<'a>(&'a self, file: &'a FileId) -> impl Iterator<Item = &'a TestError> {
        // They have no project, so the path is all there is to match.
        let errors = self.run.errors.iter();
        errors
            .filter(move |unhandled| unhandled.path.as_ref() == Some(&file.path))
            .map(|unhandled| &unhandled.error)
    }

    /// A file whose tests passed still broke the run when an error came while it ran.
    pub fn phase(&self, id: &FileId, file: &FileState) -> FilePhase {
        match self.unhandled(id).next() {
            Some(_) => FilePhase::Finished(Status::Failed),
            None => file.phase,
        }
    }

    /// What is broken, such as `3 failed` and `1 error`. Unhandled errors are not tests,
    /// so they are counted apart.
    pub fn broken(&self) -> Vec<String> {
        let failed = self.failure_count();
        let errors = self.run.errors.len();
        [
            (failed > 0).then(|| format!("{failed} failed")),
            (errors > 0).then(|| plural(errors, "error")),
        ]
        .into_iter()
        .flatten()
        .collect()
    }

    pub fn test(&self, key: &Key) -> Option<&TestReport> {
        let id = key.test.as_ref()?;
        let file = self.run.files.get(&key.file)?;
        file.tests.iter().find(|test| test.id == *id)
    }

    /// One line for the terminal history.
    pub fn outcome(&self) -> (Status, String) {
        let Phase::Finished {
            outcome,
            duration_ms,
        } = self.run.phase
        else {
            return (Status::Skipped, "stopped".to_owned());
        };
        let time = duration(duration_ms);
        let counts = summary(self.broken(), self.run.test_counts());
        let not_run = self.not_run();
        match outcome {
            _ if self.is_failing() => {
                let not_run = not_run.map_or(String::new(), |text| format!("  {text}"));
                (Status::Failed, format!("{counts}{not_run}  {time}"))
            }
            _ if let Some(not_run) = not_run => (Status::Skipped, format!("{counts}  {not_run}")),
            Outcome::Interrupted => (Status::Skipped, format!("stopped after {time}")),
            Outcome::Passed => (Status::Passed, format!("{counts}  {time}")),
            Outcome::Failed => (Status::Failed, format!("{counts}  {time}")),
        }
    }

    pub fn not_run(&self) -> Option<String> {
        let count = self.run.unfinished().count();
        (count > 0).then(|| format!("{} not run", plural(count, "file")))
    }

    /// A rerun can pass while another file is still broken from before.
    pub fn is_failing(&self) -> bool {
        !self.broken().is_empty()
    }
}

/// `broken` comes first. It replaces `counts.failed`, which misses files without tests.
pub fn summary(mut parts: Vec<String>, counts: Counts) -> String {
    let rest = [
        (counts.passed, "passed"),
        (counts.expected_failures, "expected failure"),
        (counts.skipped, "skipped"),
        (counts.todo, "todo"),
        (counts.flaky, "flaky"),
    ]
    .into_iter()
    .filter(|(count, _)| *count > 0)
    .map(|(count, label)| format!("{count} {label}"));
    parts.extend(rest);
    if parts.is_empty() {
        "no test ran".to_owned()
    } else {
        parts.join("  ")
    }
}

pub fn test_name(test: &TestReport) -> String {
    test.path.join(" > ")
}

fn neighbour(at: Option<usize>, step: isize, count: usize) -> Option<usize> {
    match at {
        Some(at) => at.checked_add_signed(step).filter(|next| *next < count),
        // The test on screen passes now, so any failure is news.
        None => (count > 0).then_some(0),
    }
}

#[cfg(test)]
mod tests {
    use milon_protocol::{Reports, UnhandledError};

    use super::*;

    fn id(path: &str) -> FileId {
        FileId {
            path: path.into(),
            project: None,
        }
    }

    fn finish(app: &mut App, path: &str, tests: &[(&str, Status)]) {
        for (name, status) in tests {
            app.on_event(Event::TestFinished {
                file: id(path),
                test: TestReport {
                    id: format!("{path}:{name}"),
                    path: vec![(*name).into()],
                    status: *status,
                    duration_ms: 1.0,
                    ..TestReport::default()
                },
            });
        }
        let failed = tests.iter().any(|(_, status)| *status == Status::Failed);
        app.on_event(Event::FileFinished {
            file: id(path),
            status: if failed {
                Status::Failed
            } else {
                Status::Passed
            },
            errors: vec![],
            timings: Timings::default(),
            obsolete: vec![],
        });
    }

    #[test]
    fn a_warning_lasts_until_the_run_after_its_own() {
        let mut app = App::default();
        app.set_note("why".into());
        start(&mut app, &["a.test.ts"]);
        assert!(app.note.is_some());
        end(&mut app, Outcome::Passed);
        assert!(app.note.is_some());
        app.set_note("the config changed".into());
        start(&mut app, &["a.test.ts"]);
        assert!(app.note.is_some());
        end(&mut app, Outcome::Passed);
        start(&mut app, &["a.test.ts"]);
        assert_eq!(app.note, None);
    }

    fn start(app: &mut App, paths: &[&str]) {
        app.on_event(Event::RunStarted {
            files: paths.iter().map(|path| id(path)).collect(),
            complete: false,
            joins: false,
        });
    }

    fn end(app: &mut App, outcome: Outcome) {
        app.on_event(Event::RunFinished {
            outcome,
            duration_ms: 5.0,
            errors: vec![],
        });
    }

    /// `a` passes, `b` has one failing test out of two.
    fn finished() -> App {
        let mut app = App::default();
        start(&mut app, &["a.test.ts", "b.test.ts"]);
        finish(&mut app, "a.test.ts", &[("adds", Status::Passed)]);
        finish(
            &mut app,
            "b.test.ts",
            &[("saves", Status::Failed), ("loads", Status::Passed)],
        );
        end(&mut app, Outcome::Failed);
        app
    }

    fn press(app: &mut App, code: KeyCode) -> Option<Effect> {
        app.on_key(KeyEvent::new(code, KeyModifiers::NONE))
    }

    fn type_text(app: &mut App, text: &str) {
        for c in text.chars() {
            press(app, KeyCode::Char(c));
        }
    }

    fn names(app: &App) -> Vec<String> {
        let name = |key: Key| key.test.unwrap_or(key.file.path);
        app.rows().into_iter().map(name).collect()
    }

    fn reruns(effect: Option<Effect>) -> Vec<String> {
        match effect {
            Some(Effect::Send(Command::Run { files, .. })) => {
                files.into_iter().map(|file| file.path).collect()
            }
            other => panic!("expected a run, got {other:?}"),
        }
    }

    #[test]
    fn failures_come_first() {
        assert_eq!(
            names(&finished()),
            ["b.test.ts", "b.test.ts:saves", "a.test.ts"]
        );
    }

    #[test]
    fn typing_filters_by_test_name_too() {
        let mut app = finished();
        type_text(&mut app, "ADDS");
        assert_eq!(names(&app), ["a.test.ts", "a.test.ts:adds"]);
        press(&mut app, KeyCode::Esc);
        assert_eq!(names(&app).len(), 3);
    }

    #[test]
    fn a_letter_typed_with_alt_gr_is_a_letter() {
        let mut app = finished();
        let alt_gr = KeyModifiers::CONTROL | KeyModifiers::ALT;
        app.on_key(KeyEvent::new(KeyCode::Char('/'), alt_gr));
        type_text(&mut app, "quit");
        assert_eq!(press(&mut app, KeyCode::Enter), Some(Effect::Quit));
        let ctrl_c = KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL);
        assert_eq!(app.on_key(ctrl_c), Some(Effect::Interrupt));
    }

    #[test]
    fn selection_follows_its_row_when_the_order_changes() {
        let mut app = finished();
        press(&mut app, KeyCode::Down);
        press(&mut app, KeyCode::Down);
        start(&mut app, &["b.test.ts"]);
        finish(&mut app, "b.test.ts", &[("saves", Status::Passed)]);
        assert_eq!(reruns(press(&mut app, KeyCode::Tab)), ["a.test.ts"]);
    }

    #[test]
    fn passing_rerun_does_not_hide_an_older_failure() {
        let mut app = finished();
        start(&mut app, &["a.test.ts"]);
        finish(&mut app, "a.test.ts", &[("adds", Status::Passed)]);
        end(&mut app, Outcome::Passed);
        assert_eq!(app.outcome().0, Status::Failed);
    }

    #[test]
    fn rerun_failed_never_becomes_run_everything() {
        let mut app = finished();
        type_text(&mut app, "/failed");
        assert_eq!(reruns(press(&mut app, KeyCode::Enter)), ["b.test.ts"]);

        let mut green = App::default();
        start(&mut green, &["a.test.ts"]);
        finish(&mut green, "a.test.ts", &[("adds", Status::Passed)]);
        type_text(&mut green, "/failed");
        assert_eq!(press(&mut green, KeyCode::Enter), None);
    }

    #[test]
    fn rerun_during_a_run_keeps_the_files_it_interrupts() {
        let mut app = App::default();
        start(&mut app, &["a.test.ts", "b.test.ts", "c.test.ts"]);
        finish(&mut app, "a.test.ts", &[("adds", Status::Passed)]);
        type_text(&mut app, "a.test");
        let files = reruns(press(&mut app, KeyCode::Tab));
        assert_eq!(files, ["a.test.ts", "b.test.ts", "c.test.ts"]);
    }

    #[test]
    fn never_green_while_a_file_did_not_run() {
        let mut app = App::default();
        start(&mut app, &["a.test.ts", "b.test.ts"]);
        finish(&mut app, "a.test.ts", &[("adds", Status::Passed)]);
        end(&mut app, Outcome::Interrupted);
        start(&mut app, &["a.test.ts"]);
        finish(&mut app, "a.test.ts", &[("adds", Status::Passed)]);
        end(&mut app, Outcome::Passed);
        assert_eq!(app.outcome().0, Status::Skipped);
    }

    #[test]
    fn a_failure_does_not_hide_files_that_did_not_run() {
        let mut app = App::default();
        start(&mut app, &["a.test.ts", "b.test.ts"]);
        finish(&mut app, "a.test.ts", &[("adds", Status::Failed)]);
        end(&mut app, Outcome::Failed);
        assert_eq!(
            app.outcome(),
            (Status::Failed, "1 failed  1 file not run  5ms".into())
        );
    }

    #[test]
    fn forced_stop_blames_the_file_that_hangs() {
        let mut app = App::default();
        start(&mut app, &["a.test.ts", "stuck.test.ts"]);
        finish(&mut app, "a.test.ts", &[("adds", Status::Passed)]);
        app.on_event(Event::FileStarted {
            file: id("stuck.test.ts"),
        });
        app.on_forced_stop();
        assert_eq!(names(&app)[0], "stuck.test.ts");
        assert_eq!(app.failure_count(), 1);
        let ready = Event::Ready {
            protocol: 1,
            engine: String::new(),
            engine_version: String::new(),
            reports: Reports::default(),
        };
        assert_eq!(reruns(app.on_event(ready)), ["a.test.ts"]);
    }

    #[test]
    fn unhandled_error_fails_a_green_run() {
        let mut app = App::default();
        start(&mut app, &["a.test.ts"]);
        finish(&mut app, "a.test.ts", &[("adds", Status::Passed)]);
        app.on_event(Event::RunFinished {
            outcome: Outcome::Failed,
            duration_ms: 5.0,
            errors: vec![UnhandledError {
                path: None,
                error: TestError {
                    name: "Error".into(),
                    message: "late".into(),
                    diff: None,
                    stack: vec![],
                },
            }],
        });
        assert_eq!(
            app.outcome(),
            (Status::Failed, "1 error  1 passed  5ms".into())
        );
        assert!(app.is_failing());
    }

    #[test]
    fn a_file_with_an_unhandled_error_is_shown_and_rerun_as_failed() {
        let mut app = finished();
        app.on_event(Event::RunFinished {
            outcome: Outcome::Failed,
            duration_ms: 5.0,
            errors: vec![UnhandledError {
                path: Some("a.test.ts".into()),
                error: TestError {
                    name: "Error".into(),
                    message: "late".into(),
                    diff: None,
                    stack: vec![],
                },
            }],
        });
        assert_eq!(
            app.outcome(),
            (Status::Failed, "1 failed  1 error  2 passed  5ms".into())
        );
        assert_eq!(names(&app), ["a.test.ts", "b.test.ts", "b.test.ts:saves"]);
        assert_eq!(app.failures().len(), 1);
        type_text(&mut app, "/failed");
        assert_eq!(
            reruns(press(&mut app, KeyCode::Enter)),
            ["a.test.ts", "b.test.ts"]
        );
    }
}
