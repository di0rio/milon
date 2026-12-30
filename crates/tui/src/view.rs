//! Turns the state into lines. The only module that knows what goes where.

use std::{collections::HashMap, fs, path::Path, time::Duration};

use milon_core::{
    state::{FilePhase, FileState, Phase},
    text::{duration, file_name, plural, remark, slow_file},
};
use milon_protocol::{FileId, Location, Status, TestError, TestReport, UnhandledError};
use ratatui::{
    Frame,
    layout::{Margin, Position},
    style::Style,
    text::{Line, Span},
};

use crate::{
    app::{Action, App, Key, Screen, summary, test_name},
    theme::{Theme, mark, space},
};

/// What the state cannot know, because it has no clock and no disk.
pub struct Context<'a> {
    pub theme: &'a Theme,
    pub root: &'a Path,
    /// Since the current run started.
    pub elapsed: Duration,
    pub running_for: &'a HashMap<FileId, Duration>,
}

impl Context<'_> {
    fn spinner(&self) -> &'static str {
        let frame = self.elapsed.as_millis() / 120;
        mark::RUNNING[frame as usize % mark::RUNNING.len()]
    }

    fn status(&self, status: Status) -> (&'static str, Style) {
        match status {
            Status::Passed => (mark::PASSED, self.theme.passed),
            Status::Failed => (mark::FAILED, self.theme.failed),
            Status::Skipped => (mark::SKIPPED, self.theme.muted),
        }
    }
}

/// Narrow, because panels are.
const TAB: &str = "  ";

/// Rows of the live area that are not results: header, gap, rule, input, hint.
const CHROME: usize = 5;

pub fn list(frame: &mut Frame, app: &App, context: &Context) {
    let t = context.theme;
    let area = frame.area();
    let width = usize::from(area.width.min(space::MAX_WIDTH));
    let room = usize::from(area.height).saturating_sub(CHROME).max(1);

    let mut lines = vec![header(app, context), Line::default()];
    let (results, position) = results(app, context, width, room, false);
    lines.extend(results);

    lines.push(Line::styled("─".repeat(width), t.line));
    let input_row = lines.len() as u16;
    lines.push(input(app, t, width));
    lines.push(footer(app, t, position, width));

    for (y, line) in (area.y..area.bottom()).zip(&lines) {
        frame.buffer_mut().set_line(area.x, y, line, area.width);
    }
    place_cursor(frame, app, area.x, area.y + input_row, width);
}

/// Whether `wide` has the room it needs.
pub fn is_wide(columns: u16, rows: u16) -> bool {
    columns >= space::WIDE.0 && rows >= space::WIDE.1
}

/// The list for a large terminal, with the selected result next to it.
pub fn wide(frame: &mut Frame, app: &App, context: &Context) {
    const DIVIDER: u16 = 3;
    let t = context.theme;
    let mut area = frame.area().inner(Margin::new(1, 1));
    let most = space::LIST_WIDTH;
    area.width = area.width.min(most + DIVIDER + space::MAX_WIDTH);
    let left = (area.width * 2 / 5).min(most);
    let right = area.width.saturating_sub(left + DIVIDER);
    let width = usize::from(area.width);

    let project = context.root.canonicalize().ok();
    let project = project.as_deref().and_then(Path::file_name);
    let project = project.map_or("".into(), |name| name.to_string_lossy());
    let mut top = vec![
        spread(
            header(app, context),
            Span::styled(fit(&project, width / 3), t.muted),
            width,
        ),
        progress(app, t, width),
    ];
    if let Some(note) = &app.note {
        // The reason comes last in a warning, and nothing else shows it here.
        let note = Line::styled(note.clone(), t.muted);
        top.extend(wrap(&note, width).into_iter().take(3));
    }
    top.push(Line::default());

    // Below the results: rule, input, hint.
    let start = area.y + top.len() as u16;
    let end = area.bottom().saturating_sub(3).max(start);
    let room = usize::from(end - start);
    let (results, position) = results(app, context, usize::from(left), room.max(1), true);
    let preview = preview(app, context, usize::from(right), room);
    let bottom = [
        Line::styled("─".repeat(width), t.line),
        input(app, t, width),
        footer(app, t, position, width),
    ];

    let bounds = area;
    let mut put = |x: u16, y: u16, line: &Line, width: u16| {
        if bounds.contains(Position::new(x, y)) {
            frame.buffer_mut().set_line(x, y, line, width);
        }
    };
    for (y, line) in (area.y..).zip(&top) {
        put(area.x, y, line, area.width);
    }
    for (y, line) in (start..end).zip(&results) {
        put(area.x, y, line, left);
    }
    for (y, line) in (start..end).zip(&preview) {
        put(area.x + left + DIVIDER, y, line, right);
    }
    for y in start..end {
        put(area.x + left + 1, y, &Line::styled("│", t.line), 1);
    }
    for (y, line) in (end..).zip(&bottom) {
        put(area.x, y, line, area.width);
    }
    place_cursor(frame, app, area.x, end + 1, width);
}

/// The part that matters of what Enter shows for the selected row, as far as it fits.
fn preview<'a>(app: &App, context: &Context, width: usize, room: usize) -> Vec<Line<'a>> {
    let t = context.theme;
    let content = match app.commands() {
        Some(commands) => match commands.get(app.selected_command()).map(|it| it.2) {
            Some(Action::Slowest) => slowest(app, t, width),
            Some(Action::Output) => output(app, t),
            _ => vec![],
        },
        None => app
            .selected_key()
            .map_or(vec![], |key| detail(app, context, &key, Some(room))),
    };
    let wrapped = content.iter().flat_map(|line| wrap(line, width));
    let mut lines: Vec<_> = wrapped.take(room + 1).collect();
    if lines.len() > room {
        lines.truncate(room.saturating_sub(2));
        let text = fit("There is more. Press Enter to read it all.", width);
        lines.extend([Line::default(), Line::styled(text, t.muted)]);
    }
    lines
}

/// How many files are done, and how they ended. The header says the same in words.
fn progress<'a>(app: &App, t: &Theme, width: usize) -> Line<'a> {
    let ended = |status| {
        let files = app.run.files.iter();
        files
            .filter(|(id, file)| app.phase(id, file) == FilePhase::Finished(status))
            .count()
    };
    let total = app.run.files.len().max(1);
    let (mut files, mut used) = (0, 0);
    let mut spans = vec![];
    for (status, style) in [
        (Status::Failed, t.failed),
        (Status::Passed, t.passed),
        (Status::Skipped, t.muted),
    ] {
        let count = ended(status);
        files += count;
        // One failure in a thousand files still shows.
        let end = (files * width / total)
            .max(used + usize::from(count > 0))
            .min(width);
        spans.push(Span::styled("━".repeat(end - used), style));
        used = end;
    }
    spans.push(Span::styled("─".repeat(width - used), t.line));
    Line::from(spans)
}

/// The rows of the list, or the commands, and which one of how many is selected.
/// With `brief`, the rows only say what ended how, because a result next to them says the rest.
fn results<'a>(
    app: &App,
    context: &Context,
    width: usize,
    room: usize,
    brief: bool,
) -> (Vec<Line<'a>>, String) {
    let t = context.theme;
    let mut lines = vec![];
    let mut position = String::new();
    if let Some(commands) = app.commands() {
        let selected = app.selected_command();
        for (i, (name, about, _)) in window(&commands, selected, room) {
            lines.push(Line::from(vec![
                gutter(t, i == selected),
                Span::styled(format!("/{name:<8}"), t.text),
                Span::styled(fit(about, width.saturating_sub(12)), t.muted),
            ]));
        }
        if commands.is_empty() {
            lines.extend(message(t, "No such command. Press Esc to clear.", width));
        }
    } else {
        let rows = app.rows();
        let selected = app.selected_index(&rows);
        for (i, key) in window(&rows, selected, room) {
            lines.push(row(app, context, key, i == selected, width, brief));
        }
        if rows.is_empty() {
            if let Some(text) = empty_text(app) {
                lines.extend(message(t, text, width));
            }
        } else if rows.len() > room {
            position = format!("{} of {}", selected + 1, rows.len());
        }
    }
    (lines, position)
}

fn footer<'a>(app: &App, t: &Theme, position: String, width: usize) -> Line<'a> {
    spread(
        Span::styled(format!("  {}", hint(app, width)), t.muted),
        Span::styled(position, t.muted),
        width,
    )
}

/// `row` is the one of the input.
fn place_cursor(frame: &mut Frame, app: &App, x: u16, row: u16, width: usize) {
    let typed = Span::raw(visible_query(app, width)).width() as u16;
    if row < frame.area().bottom() {
        frame.set_cursor_position(Position::new(x + 2 * space::GUTTER + typed, row));
    }
}

fn header<'a>(app: &App, context: &Context) -> Line<'a> {
    let t = context.theme;
    let run = &app.run;
    let counts = run.test_counts();
    let gap = || Span::raw("  ");
    let lead = |mark: &'static str, style, text: String| {
        vec![
            Span::styled(mark, style),
            Span::raw(" "),
            Span::styled(text, t.heading),
        ]
    };
    match run.phase {
        Phase::Idle => Line::from(lead(context.spinner(), t.text, "Starting".into())),
        Phase::Running => {
            let progress = format!("{} of {}", run.run_done, plural(run.run_total, "file"));
            let mut spans = lead(context.spinner(), t.text, progress);
            for broken in app.broken() {
                spans.extend([gap(), Span::styled(broken, t.failed)]);
            }
            if counts.passed > 0 {
                spans.extend([
                    gap(),
                    Span::styled(format!("{} passed", counts.passed), t.passed),
                ]);
            }
            let elapsed = duration(context.elapsed.as_millis() as f64);
            spans.extend([gap(), Span::styled(elapsed, t.muted)]);
            Line::from(spans)
        }
        Phase::Finished { .. } if run.files.is_empty() => {
            Line::from(lead(mark::SKIPPED, t.muted, "No test files".into()))
        }
        Phase::Finished { .. } => {
            let (status, _) = app.outcome();
            let (glyph, style) = context.status(status);
            let text = match status {
                // A missed coverage threshold fails a run where nothing is broken.
                Status::Failed if !app.is_failing() => "Run failed".into(),
                Status::Failed => app.broken().join("  "),
                Status::Passed => "All passed".into(),
                Status::Skipped => app.not_run().unwrap_or_else(|| "Stopped".into()),
            };
            let rest = summary(vec![], counts);
            let mut spans = lead(glyph, style, text);
            if counts.passed + counts.skipped + counts.flaky > 0 || status != Status::Failed {
                spans.extend([gap(), Span::styled(rest, t.muted)]);
            }
            if status == Status::Failed
                && let Some(not_run) = app.not_run()
            {
                spans.extend([gap(), Span::styled(not_run, t.muted)]);
            }
            spans.extend([gap(), Span::styled("watching for changes", t.muted)]);
            Line::from(spans)
        }
    }
}

fn row<'a>(
    app: &App,
    context: &Context,
    key: &Key,
    selected: bool,
    width: usize,
    brief: bool,
) -> Line<'a> {
    let t = context.theme;
    let file = &app.run.files[&key.file];
    if let Some(test) = app.test(key) {
        let (glyph, style) = test_mark(context, test);
        let name = test_name(test);
        let room = width.saturating_sub(6);
        let shown = fit(&name, room);
        let left = room.saturating_sub(Span::raw(shown.as_str()).width() + 2);
        let why = test.errors.first().map_or("", first_line);
        return Line::from(vec![
            gutter(t, selected),
            Span::raw("  "),
            Span::styled(glyph, style),
            Span::raw(" "),
            Span::styled(shown, t.text),
            Span::raw("  "),
            Span::styled(
                if left > 8 && !brief {
                    fit(why, left)
                } else {
                    String::new()
                },
                t.muted,
            ),
        ]);
    }

    let (glyph, style) = match app.phase(&key.file, file) {
        FilePhase::Queued => (mark::QUEUED, t.muted),
        FilePhase::Running => (context.spinner(), t.text),
        FilePhase::Finished(Status::Passed) if file.tests.iter().any(|test| test.flaky) => {
            (mark::FLAKY, t.text)
        }
        FilePhase::Finished(status) => context.status(status),
    };
    let time = match file.phase {
        FilePhase::Queued => String::new(),
        FilePhase::Running => context
            .running_for
            .get(&key.file)
            .map_or(String::new(), |time| duration(time.as_millis() as f64)),
        FilePhase::Finished(_) => duration(file.duration_ms()),
    };
    let tests = match file.tests.len() {
        0 => String::new(),
        count => plural(count, "test"),
    };
    let facts = if brief || width < usize::from(space::COMPACT_WIDTH) {
        String::new()
    } else {
        format!("  {tests:>9}  {time:>7}")
    };
    let room = width.saturating_sub(4 + facts.len());
    let name = file_name(&key.file);
    let path = fit_path(&name, room);
    // A file that broke outside its tests has no row below it to say why.
    let left = room.saturating_sub(Span::raw(path.as_str()).width() + 2);
    let why = match file
        .errors
        .first()
        .or_else(|| app.unhandled(&key.file).next())
    {
        Some(error) if left > 8 && !brief => format!("  {}", fit(first_line(error), left)),
        _ => String::new(),
    };
    spread(
        Line::from(vec![
            gutter(t, selected),
            Span::styled(glyph, style),
            Span::raw(" "),
            Span::styled(path, t.text),
            Span::styled(why, t.muted),
        ]),
        Span::styled(facts, t.muted),
        width,
    )
}

fn test_mark(context: &Context, test: &TestReport) -> (&'static str, Style) {
    if test.flaky {
        (mark::FLAKY, context.theme.text)
    } else {
        context.status(test.status)
    }
}

fn empty_text(app: &App) -> Option<&'static str> {
    match app.run.phase {
        Phase::Idle => None,
        _ if !app.query.is_empty() => Some("No test matches. Press Esc to clear."),
        Phase::Finished { .. } => Some(
            "No test files here. Check the name you typed, or `include` in your Vitest config.",
        ),
        Phase::Running => None,
    }
}

fn input<'a>(app: &App, t: &Theme, width: usize) -> Line<'a> {
    let text = if app.query.is_empty() {
        Span::styled("type to filter, / for commands", t.muted)
    } else {
        Span::styled(visible_query(app, width), t.text)
    };
    Line::from(vec![
        Span::raw("  "),
        Span::styled(mark::PROMPT, t.text),
        Span::raw(" "),
        text,
    ])
}

/// The end of a long query matters more than its start.
fn visible_query(app: &App, width: usize) -> String {
    fit_path(&app.query, width.saturating_sub(5))
}

fn hint(app: &App, width: usize) -> &'static str {
    if app.commands().is_some() {
        "enter run   esc clear"
    } else if width < usize::from(space::COMPACT_WIDTH) {
        "enter open  tab rerun"
    } else {
        "enter open   tab rerun   ↑↓ move   ctrl-c quit"
    }
}

/// A full screen view. Returns the highest useful scroll position.
pub fn reading(frame: &mut Frame, app: &App, context: &Context) -> usize {
    let t = context.theme;
    let area = frame.area();
    let width = usize::from(area.width.min(space::MAX_WIDTH));
    let height = usize::from(area.height).saturating_sub(2);

    let content = match &app.screen {
        Screen::List => vec![],
        Screen::Detail(key) => detail(app, context, key, None),
        Screen::Slowest => slowest(app, t, width),
        Screen::Output => output(app, t),
    };
    let lines: Vec<_> = content.iter().flat_map(|line| wrap(line, width)).collect();
    let last = lines.len().saturating_sub(height);
    let start = app.scroll.min(last);

    for (y, line) in (area.y..).zip(lines.iter().skip(start).take(height)) {
        frame.buffer_mut().set_line(area.x, y, line, area.width);
    }
    if area.height >= 2 {
        let keys = match app.screen {
            Screen::Detail(_) if app.failures().len() > 1 => {
                "esc back   tab rerun   ←→ other failures"
            }
            Screen::Detail(_) => "esc back   tab rerun",
            _ => "esc back",
        };
        let more = (start * 100)
            .checked_div(last)
            .map_or(String::new(), |percent| format!("↑↓ {percent}%"));
        let rule = Line::styled("─".repeat(width), t.line);
        let hint = spread(
            Span::styled(keys, t.muted),
            Span::styled(more, t.muted),
            width,
        );
        let buffer = frame.buffer_mut();
        buffer.set_line(area.x, area.bottom() - 2, &rule, area.width);
        buffer.set_line(area.x, area.bottom() - 1, &hint, area.width);
    }
    last
}

/// With `room` it is brief: what passed is left out while something is broken. It also stops soon
/// after that many lines, because it is made again for each frame and reads the source files.
fn detail<'a>(app: &App, context: &Context, key: &Key, room: Option<usize>) -> Vec<Line<'a>> {
    let t = context.theme;
    let brief = room.is_some();
    let is_full = |lines: &Vec<_>| room.is_some_and(|room| lines.len() > room);
    let Some(file) = app.run.files.get(&key.file) else {
        return vec![Line::raw("This file is gone.")];
    };
    let mut lines = vec![Line::styled(file_name(&key.file), t.heading)];
    match file.phase {
        FilePhase::Queued => lines.push(Line::styled("Waiting to run.", t.muted)),
        FilePhase::Running => lines.push(Line::styled("Running.", t.muted)),
        FilePhase::Finished(_) if brief => {}
        FilePhase::Finished(_) => lines.push(Line::styled(time_split(file), t.muted)),
    }

    let one = app.test(key);
    let failing: Vec<_> = match one {
        Some(test) => vec![test],
        None => file.failed_tests().collect(),
    };
    for error in file.errors.iter().filter(|_| one.is_none()) {
        lines.push(Line::default());
        lines.extend(explain(context, error));
    }
    for error in app.unhandled(&key.file).filter(|_| one.is_none()) {
        lines.extend([
            Line::default(),
            Line::styled(
                "Unhandled error while this file was running. It may not come from it.",
                t.muted,
            ),
        ]);
        lines.extend(explain(context, error));
    }
    for test in failing {
        if is_full(&lines) {
            return lines;
        }
        let (glyph, style) = test_mark(context, test);
        lines.extend([
            Line::default(),
            Line::from(vec![
                Span::styled(glyph, style),
                Span::raw(" "),
                Span::styled(test_name(test), t.heading),
                Span::styled(format!("  {}", duration(test.duration_ms)), t.muted),
            ]),
        ]);
        lines.extend(annotations(t, test));
        for error in &test.errors {
            lines.extend(explain(context, error));
        }
    }

    let broken = app.phase(&key.file, file) == FilePhase::Finished(Status::Failed);
    if one.is_none() && !(brief && broken) {
        let others: Vec<_> = file
            .tests
            .iter()
            .filter(|test| test.status != Status::Failed)
            .collect();
        if !others.is_empty() {
            lines.push(Line::default());
        }
        for test in others {
            if is_full(&lines) {
                return lines;
            }
            let (glyph, style) = test_mark(context, test);
            lines.push(Line::from(vec![
                Span::styled(glyph, style),
                Span::raw(" "),
                Span::styled(test_name(test), t.text),
                Span::styled(format!("  {}", duration(test.duration_ms)), t.muted),
                Span::styled(
                    remark(test).map_or(String::new(), |text| format!("  {text}")),
                    t.muted,
                ),
            ]));
            lines.extend(annotations(t, test));
        }
    }
    if one.is_none() && !brief && !file.obsolete.is_empty() {
        lines.extend([
            Line::default(),
            Line::styled("Snapshots that no test uses", t.heading),
        ]);
        let names = file.obsolete.iter();
        lines.extend(names.map(|name| Line::styled(name.clone(), t.muted)));
    }
    if !file.logs.is_empty() {
        lines.extend([
            Line::default(),
            Line::styled("Printed by this file", t.heading),
        ]);
        lines.extend(
            file.logs
                .iter()
                .take(room.map_or(usize::MAX, |room| room + 1))
                .map(|(_, log)| Line::styled(log.clone(), t.muted)),
        );
    }
    lines
}

fn annotations<'a>(t: &Theme, test: &TestReport) -> impl Iterator<Item = Line<'a>> {
    let style = t.muted;
    let lines = test.annotations.iter();
    lines.map(move |it| Line::styled(format!("  {}: {}", it.kind, it.message), style))
}

fn explain<'a>(context: &Context, error: &TestError) -> Vec<Line<'a>> {
    let t = context.theme;
    let mut lines: Vec<_> = format!("{}: {}", error.name, error.message)
        .lines()
        .map(|line| Line::styled(line.to_owned(), t.text))
        .collect();
    // The place comes before the diff, which can be longer than a small panel.
    if let Some(at) = error.stack.first() {
        lines.push(Line::default());
        lines.push(place(at, t.text));
        lines.extend(source(context, at));
    }
    if let Some(diff) = &error.diff {
        lines.push(Line::default());
        lines.extend(diff.lines().map(|line| {
            // Vitest marks what the test expected with `-` and what it got with `+`.
            let style = match line.as_bytes().first() {
                Some(b'-') => t.passed,
                Some(b'+') => t.failed,
                _ => t.muted,
            };
            Line::styled(format!("  {line}"), style)
        }));
    }
    if error.stack.len() > 1 {
        lines.push(Line::default());
    }
    lines.extend(error.stack.iter().skip(1).map(|at| place(at, t.muted)));
    lines
}

/// Editors turn `path:line:column` into a link.
fn place<'a>(at: &Location, style: Style) -> Line<'a> {
    Line::styled(format!("{}:{}:{}", at.path, at.line, at.column), style)
}

/// The failing line with two lines around it.
fn source<'a>(context: &Context, at: &Location) -> Vec<Line<'a>> {
    let t = context.theme;
    let Ok(text) = fs::read_to_string(context.root.join(&at.path)) else {
        return vec![];
    };
    let target = at.line as usize;
    text.lines()
        .enumerate()
        .map(|(i, line)| (i + 1, line.replace('\t', TAB)))
        .skip(target.saturating_sub(3))
        .take_while(|(number, _)| *number <= target + 2)
        .map(|(number, line)| {
            let (bar, style) = if number == target {
                (mark::SELECTED, t.text)
            } else {
                (" ", t.muted)
            };
            Line::from(vec![
                Span::styled(bar, t.failed),
                Span::styled(format!("{number:>4}  "), t.muted),
                Span::styled(line, style),
            ])
        })
        .collect()
}

fn time_split(file: &FileState) -> String {
    let t = &file.timings;
    let parts: Vec<_> = [
        ("environment", t.environment),
        ("setup", t.setup),
        ("import", t.import),
        ("tests", t.tests),
    ]
    .into_iter()
    .filter(|(_, ms)| *ms >= 1.0)
    .map(|(name, ms)| format!("{name} {}", duration(ms)))
    .collect();
    parts.join("   ")
}

fn slowest<'a>(app: &App, t: &Theme, width: usize) -> Vec<Line<'a>> {
    let mut files: Vec<_> = app
        .run
        .files
        .iter()
        .filter(|(_, file)| matches!(file.phase, FilePhase::Finished(_)))
        .collect();
    if files.is_empty() {
        return vec![Line::raw("Nothing finished yet.")];
    }
    files.sort_by(|a, b| b.1.duration_ms().total_cmp(&a.1.duration_ms()));

    let total = |pick: fn(&FileState) -> f64| files.iter().map(|(_, file)| pick(file)).sum::<f64>();
    let phases = [
        (
            "environment",
            total(|f| f.timings.environment),
            "starting jsdom, happy-dom or similar",
        ),
        (
            "setup",
            total(|f| f.timings.setup),
            "running your setup files",
        ),
        (
            "import",
            total(|f| f.timings.import),
            "loading each test file and what it imports",
        ),
        ("tests", total(|f| f.timings.tests), "running the tests"),
    ];
    let all = phases.iter().map(|(_, ms, _)| ms).sum::<f64>().max(1.0);

    let mut lines = vec![
        Line::styled("Where the time goes", t.heading),
        Line::styled(
            "Added up over all files. They run in parallel, so you wait less.",
            t.muted,
        ),
        Line::default(),
    ];
    for (name, ms, about) in phases {
        let share = ms * 100.0 / all;
        lines.push(Line::from(vec![
            Span::styled(
                format!("{share:>4.0}%  {name:<12}{:>7}", duration(ms)),
                t.text,
            ),
            Span::styled(format!("  {about}"), t.muted),
        ]));
    }
    if let Phase::Finished { duration_ms, .. } = app.run.phase {
        let slow = slow_file(&app.run, duration_ms);
        if !slow.is_empty() {
            lines.push(Line::default());
        }
        lines.extend(slow.into_iter().map(|text| Line::styled(text, t.text)));
    }
    lines.extend([Line::default(), Line::styled("Slowest files", t.heading)]);
    for (id, file) in files.iter().take(15) {
        let time = duration(file.duration_ms());
        let path = fit_path(&file_name(id), width.saturating_sub(9));
        lines.push(Line::from(format!("{time:>7}  {path}")));
        lines.push(Line::styled(
            format!("         {}", time_split(file)),
            t.muted,
        ));
    }
    lines
}

fn output<'a>(app: &App, t: &Theme) -> Vec<Line<'a>> {
    let mut lines = vec![];
    if !app.run.errors.is_empty() {
        lines.extend([Line::styled("Unhandled errors", t.heading), Line::default()]);
    }
    for UnhandledError { path, error } in &app.run.errors {
        if let Some(path) = path {
            lines.push(Line::styled(format!("While {path} was running"), t.muted));
        }
        lines.push(Line::styled(
            format!("{}: {}", error.name, error.message),
            t.failed,
        ));
        lines.extend(error.stack.iter().map(|at| place(at, t.text)));
        lines.push(Line::default());
    }
    if !app.run.logs.is_empty() || app.run.errors.is_empty() {
        lines.extend([
            Line::styled("Printed outside any test file", t.heading),
            Line::default(),
        ]);
    }
    if app.run.logs.is_empty() && app.run.errors.is_empty() {
        lines.push(Line::styled("Nothing.", t.muted));
    }
    lines.extend(app.run.logs.iter().map(|log| Line::raw(log.clone())));
    lines
}

fn gutter<'a>(t: &Theme, selected: bool) -> Span<'a> {
    let text = if selected {
        format!("{} ", mark::SELECTED)
    } else {
        "  ".into()
    };
    Span::styled(text, t.text)
}

fn message<'a>(t: &Theme, text: &str, width: usize) -> Vec<Line<'a>> {
    wrap(&Line::styled(format!("  {text}"), t.muted), width)
}

fn first_line(error: &TestError) -> &str {
    error.message.lines().next().unwrap_or_default()
}

/// The part of `items` that keeps `selected` visible, with original indexes.
fn window<T>(items: &[T], selected: usize, room: usize) -> impl Iterator<Item = (usize, &T)> {
    let start = (selected + 1).saturating_sub(room);
    items.iter().enumerate().skip(start).take(room)
}

/// `left` and `right` at the two ends of a line.
fn spread<'a>(left: impl Into<Line<'a>>, right: Span<'a>, width: usize) -> Line<'a> {
    let mut line = left.into();
    let gap = width.saturating_sub(line.width() + right.width());
    line.push_span(Span::raw(" ".repeat(gap)));
    line.push_span(right);
    line
}

/// Cuts the end. A terminal row cannot hold line breaks and tabs.
fn fit(text: &str, width: usize) -> String {
    let text = text.replace(char::is_control, " ");
    if Span::raw(text.as_str()).width() <= width {
        return text;
    }
    let mut cut = String::new();
    for c in text.chars() {
        if Span::raw(format!("{cut}{c}…")).width() > width {
            break;
        }
        cut.push(c);
    }
    cut + "…"
}

/// Cuts the start, because the file name is at the end of a path.
fn fit_path(path: &str, width: usize) -> String {
    if Span::raw(path).width() <= width {
        return path.to_owned();
    }
    let mut start = path.len();
    for (i, _) in path.char_indices().rev() {
        if Span::raw(format!("…{}", &path[i..])).width() > width {
            break;
        }
        start = i;
    }
    format!("…{}", &path[start..])
}

/// Ratatui can wrap, but does not say into how many lines, and scrolling needs that. It also
/// drops line breaks and tabs without a trace.
pub fn wrap<'a>(line: &Line<'a>, width: usize) -> Vec<Line<'a>> {
    let mut lines = vec![Line::default().style(line.style)];
    let mut used = 0;
    let parts = line.spans.iter().flat_map(|span| {
        let parts = span.content.split('\n').enumerate();
        parts.map(|(at, part)| (at > 0, Span::styled(part.replace('\t', TAB), span.style)))
    });
    for (breaks, span) in parts {
        if breaks {
            lines.push(Line::default().style(line.style));
            used = 0;
        }
        for grapheme in span.styled_graphemes(Style::new()) {
            let piece = Span::styled(grapheme.symbol.to_owned(), grapheme.style);
            if used + piece.width() > width.max(1) {
                lines.push(Line::default().style(line.style));
                used = 0;
            }
            used += piece.width();
            let last = lines.last_mut().expect("starts with one line");
            match last.spans.last_mut() {
                Some(end) if end.style == piece.style => {
                    end.content.to_mut().push_str(&piece.content)
                }
                _ => last.push_span(piece),
            }
        }
    }
    lines
}

#[cfg(test)]
mod tests {
    use milon_protocol::{Event, Outcome, Timings};

    use super::*;
    use crate::theme::{Background, Colors};

    /// `a.test.ts` passed, and an error was thrown outside its tests.
    fn thrown_late() -> (App, FileId) {
        let id = FileId {
            path: "a.test.ts".into(),
            project: None,
        };
        let mut app = App::default();
        app.on_event(Event::RunStarted {
            files: vec![id.clone()],
            complete: true,
            joins: false,
        });
        app.on_event(Event::FileFinished {
            file: id.clone(),
            status: Status::Passed,
            errors: vec![],
            timings: Timings::default(),
            obsolete: vec![],
        });
        app.on_event(Event::RunFinished {
            outcome: Outcome::Failed,
            duration_ms: 5.0,
            errors: vec![UnhandledError {
                path: Some(id.path.clone()),
                error: TestError {
                    name: "Error".into(),
                    message: "thrown too late".into(),
                    diff: None,
                    stack: vec![],
                },
            }],
        });
        (app, id)
    }

    fn text(lines: &[Line]) -> String {
        let lines: Vec<_> = lines.iter().map(Line::to_string).collect();
        lines.join("\n")
    }

    #[test]
    fn an_unhandled_error_tells_the_same_story_everywhere() {
        let (app, file) = thrown_late();
        let theme = Theme::new(Background::Dark, Colors::None);
        let running_for = HashMap::new();
        let context = Context {
            theme: &theme,
            root: Path::new("."),
            elapsed: Duration::ZERO,
            running_for: &running_for,
        };
        let key = Key { file, test: None };

        let header = header(&app, &context).to_string();
        assert!(header.starts_with("✗ 1 error  "), "{header}");
        assert!(!header.contains("failed"), "{header}");

        let row = row(&app, &context, &key, false, 80, false).to_string();
        assert!(row.contains("✗ a.test.ts  thrown too late"), "{row}");

        let detail = text(&detail(&app, &context, &key, None));
        assert!(detail.contains("It may not come from it."), "{detail}");
        assert!(detail.contains("Error: thrown too late"), "{detail}");

        let output = text(&output(&app, &theme));
        assert!(output.starts_with("Unhandled errors"), "{output}");
        assert!(!output.contains("Printed outside"), "{output}");
    }

    /// What a terminal of 60 x 12 shows.
    fn drawn(app: &App, elapsed: Duration, draw: impl Fn(&mut Frame, &App, &Context)) -> String {
        drawn_in((60, 12), app, elapsed, draw)
    }

    fn drawn_in(
        (columns, rows): (u16, u16),
        app: &App,
        elapsed: Duration,
        draw: impl Fn(&mut Frame, &App, &Context),
    ) -> String {
        let theme = Theme::new(Background::Dark, Colors::None);
        let running_for = HashMap::new();
        let context = Context {
            theme: &theme,
            root: Path::new("."),
            elapsed,
            running_for: &running_for,
        };
        let backend = ratatui::backend::TestBackend::new(columns, rows);
        let mut terminal = ratatui::Terminal::new(backend).unwrap();
        terminal.draw(|frame| draw(frame, app, &context)).unwrap();
        let buffer = terminal.backend().buffer();
        let rows = (0..rows).map(|y| {
            let row: String = (0..columns).map(|x| buffer[(x, y)].symbol()).collect();
            row.trim_end().to_owned()
        });
        rows.collect::<Vec<_>>().join("\n")
    }

    /// One file passed, one failed, one still runs, and one waits.
    fn half_done() -> App {
        let id = |path: &str| FileId {
            path: path.into(),
            project: None,
        };
        let mut app = App::default();
        app.on_event(Event::RunStarted {
            files: ["a", "b", "c", "d"]
                .map(|it| id(&format!("src/{it}.test.ts")))
                .into(),
            complete: true,
            joins: false,
        });
        for (path, status) in [
            ("src/a.test.ts", Status::Passed),
            ("src/b.test.ts", Status::Failed),
        ] {
            let failed = status == Status::Failed;
            let error = TestError {
                name: "AssertionError".into(),
                message: "expected 1\tto be 2\nsecond line".into(),
                diff: Some("- 2\n+ 1".into()),
                stack: vec![],
            };
            app.on_event(Event::TestFinished {
                file: id(path),
                test: TestReport {
                    id: path.into(),
                    path: vec!["cart".into(), "adds\nup".into()],
                    status,
                    duration_ms: 12.0,
                    errors: failed.then_some(error).into_iter().collect(),
                    ..TestReport::default()
                },
            });
            app.on_event(Event::Log {
                stream: milon_protocol::Stream::Stdout,
                text: "a\tb".into(),
                file: Some(id(path)),
            });
            app.on_event(Event::FileFinished {
                file: id(path),
                status,
                errors: vec![],
                timings: Timings {
                    tests: 12.0,
                    ..Timings::default()
                },
                obsolete: vec![],
            });
        }
        app.on_event(Event::FileStarted {
            file: id("src/c.test.ts"),
        });
        app
    }

    #[test]
    fn the_list_in_a_small_panel() {
        let shown = drawn(&half_done(), Duration::ZERO, list);
        assert_eq!(shown, LIST, "\n{shown}");
    }

    #[test]
    fn one_failure_in_a_small_panel() {
        let mut app = half_done();
        app.screen = Screen::Detail(app.failures().remove(0));
        let shown = drawn(&app, Duration::ZERO, |frame, app, context| {
            reading(frame, app, context);
        });
        assert_eq!(shown, DETAIL, "\n{shown}");
    }

    #[test]
    fn a_large_terminal_shows_the_result_next_to_the_list() {
        let mut app = half_done();
        app.note = Some("The type tests run with Vitest's own engine.".into());
        let shown = drawn_in((126, 18), &app, Duration::ZERO, wide);
        assert_eq!(shown, WIDE, "\n{shown}");
    }

    #[test]
    fn only_what_broke_shows_next_to_the_list() {
        let mut app = half_done();
        let mut test = app.run.files.values().next().unwrap().tests[0].clone();
        test.id = "fine".into();
        test.path = vec!["is fine".into()];
        let file = app.failures().remove(0).file;
        app.on_event(Event::TestFinished {
            file: file.clone(),
            test,
        });
        assert!(!drawn_in((126, 30), &app, Duration::ZERO, wide).contains("is fine"));
        app.screen = Screen::Detail(Key { file, test: None });
        let all = drawn_in((126, 30), &app, Duration::ZERO, |frame, app, context| {
            reading(frame, app, context);
        });
        assert!(all.contains("is fine"), "{all}");
    }

    #[test]
    fn a_file_with_many_failures_is_not_explained_whole_for_each_frame() {
        let mut app = half_done();
        let key = app.failures().remove(0);
        let test = app.test(&key).unwrap().clone();
        for i in 0..500 {
            let mut test = test.clone();
            test.id = format!("{i}");
            let file = key.file.clone();
            app.on_event(Event::TestFinished { file, test });
        }
        let theme = Theme::new(Background::Dark, Colors::None);
        let running_for = HashMap::new();
        let context = Context {
            theme: &theme,
            root: Path::new("."),
            elapsed: Duration::ZERO,
            running_for: &running_for,
        };
        let file = Key { test: None, ..key };
        assert!(detail(&app, &context, &file, None).len() > 1000);
        assert!(detail(&app, &context, &file, Some(20)).len() < 50);
    }

    #[test]
    fn a_long_result_says_that_there_is_more() {
        let app = half_done();
        let shown = drawn_in((100, 12), &app, Duration::ZERO, wide);
        assert!(shown.contains("There is more. Press Enter"), "{shown}");
    }

    const WIDE: &str = "
 ◐ 2 of 4 files  1 failed  1 passed  0ms                                                                                  tui
 ━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━━──────────────────────────────────────────────────────────────
 The type tests run with Vitest's own engine.

 ▌ ✗ src/b.test.ts                                 │ src/b.test.ts
     ✗ cart > adds up                              │
   ◐ src/c.test.ts                                 │ ✗ cart > adds
   · src/d.test.ts                                 │ up  12ms
   ✓ src/a.test.ts                                 │ AssertionError: expected 1  to be 2
                                                   │ second line
                                                   │
                                                   │
                                                   │ There is more. Press Enter to read it all.
 ────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────
   › type to filter, / for commands
   enter open   tab rerun   ↑↓ move   ctrl-c quit
";
    const LIST: &str = "\
◐ 2 of 4 files  1 failed  1 passed  0ms

▌ ✗ src/b.test.ts                            1 test     12ms
    ✗ cart > adds up  expected 1 to be 2
  ◐ src/c.test.ts
  · src/d.test.ts
  ✓ src/a.test.ts                            1 test     12ms
────────────────────────────────────────────────────────────
  › type to filter, / for commands
  enter open   tab rerun   ↑↓ move   ctrl-c quit

";
    const DETAIL: &str = "\
src/b.test.ts
tests 12ms

✗ cart > adds
up  12ms
AssertionError: expected 1  to be 2
second line

  - 2
  + 1
────────────────────────────────────────────────────────────
esc back   tab rerun                                   ↑↓ 0%";

    use proptest::prelude::*;
    use ratatui::crossterm::event::{KeyCode, KeyEvent, KeyModifiers};

    /// Names with letters of two columns, of none, and with characters that move the cursor.
    fn name() -> impl Strategy<Value = String> {
        let part = prop::sample::select(vec![
            "a",
            "/",
            "src",
            ".test.ts",
            " ",
            "日本",
            "e\u{301}",
            "👩‍👩‍👧",
            "\t",
            "\n",
            "\u{1b}[31m",
            "\r",
            "\u{200b}",
            "loooooooooooong",
        ]);
        prop::collection::vec(part, 0..6).prop_map(|it| it.concat())
    }

    #[derive(Debug, Clone)]
    enum Step {
        Event(Event),
        Key(KeyCode),
        Stuck,
    }

    fn step() -> impl Strategy<Value = Step> {
        let status = || prop::sample::select(vec![Status::Passed, Status::Failed, Status::Skipped]);
        // Few files, so that events meet.
        let file = || {
            (0..3usize, any::<bool>()).prop_map(|(at, project)| FileId {
                path: ["a.test.ts", "src/日本/b.test.ts", "c"][at].into(),
                project: project.then(|| "p".into()),
            })
        };
        let error = || {
            (name(), prop::option::of(name())).prop_map(|(message, diff)| TestError {
                name: "Error".into(),
                message,
                diff,
                stack: vec![],
            })
        };
        let event = prop_oneof![
            (
                prop::collection::vec(file(), 0..3),
                any::<bool>(),
                any::<bool>()
            )
                .prop_map(|(files, complete, joins)| Event::RunStarted {
                    files,
                    complete,
                    joins
                }),
            file().prop_map(|file| Event::FileStarted { file }),
            (file(), name(), status(), error(), any::<bool>()).prop_map(
                |(file, name, status, error, flaky)| Event::TestFinished {
                    file,
                    test: TestReport {
                        id: name.clone(),
                        path: vec![name],
                        status,
                        flaky,
                        errors: vec![error],
                        ..TestReport::default()
                    },
                }
            ),
            (file(), status(), prop::collection::vec(error(), 0..2)).prop_map(
                |(file, status, errors)| Event::FileFinished {
                    file,
                    status,
                    errors,
                    timings: Timings::default(),
                    obsolete: vec![],
                }
            ),
            (name(), prop::option::of(file())).prop_map(|(text, file)| Event::Log {
                stream: milon_protocol::Stream::Stdout,
                text,
                file,
            }),
            file().prop_map(|file| Event::FileInterrupted { file }),
            file().prop_map(|file| Event::FileRemoved { path: file.path }),
            (prop::option::of(name()), error()).prop_map(|(path, error)| Event::RunFinished {
                outcome: Outcome::Failed,
                duration_ms: 5.0,
                errors: vec![UnhandledError { path, error }],
            }),
        ];
        let key = prop::sample::select(vec![
            KeyCode::Up,
            KeyCode::Down,
            KeyCode::PageUp,
            KeyCode::PageDown,
            KeyCode::Left,
            KeyCode::Right,
            KeyCode::Home,
            KeyCode::Enter,
            KeyCode::Esc,
            KeyCode::Tab,
            KeyCode::Backspace,
            KeyCode::Char('/'),
            KeyCode::Char('s'),
            KeyCode::Char('o'),
            KeyCode::Char('a'),
            KeyCode::Char('日'),
            KeyCode::Char(' '),
        ]);
        prop_oneof![
            4 => event.prop_map(Step::Event),
            4 => key.prop_map(Step::Key),
            1 => Just(Step::Stuck),
        ]
    }

    proptest! {
        /// A panic here would leave the terminal of the user broken.
        #[test]
        fn nothing_that_happens_breaks_the_drawing(
            steps in prop::collection::vec(step(), 0..25),
            width in 1u16..200,
            height in 1u16..45,
        ) {
            let theme = Theme::new(Background::Dark, Colors::None);
            let running_for = HashMap::new();
            let context = Context {
                theme: &theme,
                root: Path::new("."),
                elapsed: Duration::ZERO,
                running_for: &running_for,
            };
            let backend = ratatui::backend::TestBackend::new(width, height);
            let mut terminal = ratatui::Terminal::new(backend).unwrap();
            let mut app = App::default();
            for step in steps {
                match step {
                    Step::Event(event) => drop(app.on_event(event)),
                    Step::Key(code) => drop(app.on_key(KeyEvent::new(code, KeyModifiers::NONE))),
                    Step::Stuck => app.on_forced_stop(),
                }
                terminal.draw(|frame| wide(frame, &app, &context)).unwrap();
                terminal.draw(|frame| {
                    if app.screen == crate::app::Screen::List {
                        list(frame, &app, &context);
                    } else {
                        app.scroll = reading(frame, &app, &context);
                    }
                }).unwrap();
                let shown: String = terminal.backend().buffer().content().iter().map(|cell| cell.symbol()).collect();
                prop_assert!(!shown.contains('\u{1b}') && !shown.contains('\r'), "{shown:?}");
                let rows = app.rows();
                prop_assert!(rows.is_empty() || app.selected_index(&rows) < rows.len());
            }
        }

        #[test]
        fn a_wrapped_line_loses_nothing_and_fits(text in name(), width in 2usize..20) {
            let lines = wrap(&Line::from(text.clone()), width);
            for line in &lines {
                prop_assert!(line.width() <= width, "{line:?}");
            }
            let kept = |text: &str| text.chars().filter(|it| !it.is_control() && !it.is_whitespace() && *it != '\u{200b}').collect::<String>();
            let all: String = lines.iter().map(Line::to_string).collect();
            prop_assert_eq!(kept(&all), kept(&text));
        }
    }
}
