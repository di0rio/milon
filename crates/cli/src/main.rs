mod git;
mod junit;
mod merge;
mod report;

use std::{
    collections::HashSet,
    ffi::OsString,
    io::{IsTerminal, stdin, stdout},
    path::PathBuf,
    pin::pin,
    process::ExitCode,
    time::Duration,
};

use clap::{CommandFactory, Parser, error::ErrorKind};
use milon_core::{
    engine::{self, Engine, Kind, terminated},
    state::{Phase, RunState},
};
use milon_protocol::{Command, Event, Outcome, Reports, Settings, Shard};
use milon_tui::app::App;
use serde_json::{Map, Value, json};

use git::Changed;

/// Run the tests of a JavaScript or TypeScript project.
///
/// In a terminal, milon stays open and runs the affected tests when you save a file.
/// In CI and in pipes, it runs once and prints plain text.
#[derive(Parser)]
#[command(
    version,
    args_conflicts_with_subcommands = true,
    after_help = "Examples:\n  milon\n  milon button\n  milon run -t 'adds two numbers'"
)]
struct Args {
    #[command(subcommand)]
    command: Option<Mode>,

    #[command(flatten)]
    options: Options,
}

#[derive(clap::Subcommand)]
enum Mode {
    /// Run once, print plain text and exit
    Run(Options),
    /// Run once, only the tests that load one of these files
    Related(Options),
    /// Put the parts of --shard together: results, coverage and its thresholds
    Merge(merge::Merge),
}

#[derive(clap::Args)]
struct Options {
    /// Run only files whose path contains one of these. `a.test.ts:12` runs the test on that line
    filters: Vec<String>,

    /// Run only tests whose full name matches this regular expression
    #[arg(
        short = 't',
        long = "test-name",
        aliases = ["testNamePattern", "test-name-pattern"],
        value_name = "PATTERN"
    )]
    test_name: Option<String>,

    /// Write new and changed snapshots, then exit
    #[arg(short, long)]
    update: bool,

    /// Stop after this many failed tests
    #[arg(long, value_name = "NUMBER")]
    bail: Option<usize>,

    /// Run once, only the tests affected by what is not committed. With a branch or commit,
    /// also by the commits since then
    #[arg(long, value_name = "REF", num_args = 0..=1)]
    changed: Option<Option<String>>,

    /// Run once, only the tests that failed or load something else than when they last passed with
    /// this flag. It needs no git, and does not notice files that a test reads by itself
    #[arg(long, alias = "sinceLastRun", conflicts_with_all = ["changed", "shard"])]
    since_last_run: bool,

    /// Run again and again until something fails, to find a test that only fails sometimes.
    /// It stops after 100 runs, or after as many as you say: `--until-fail=500`. It leaves out type
    /// tests, which end in the same way each time
    #[arg(
        long,
        value_name = "RUNS",
        num_args = 0..=1,
        require_equals = true,
        default_missing_value = "100",
        value_parser = clap::value_parser!(u32).range(1..),
        conflicts_with_all = ["since_last_run", "save", "update", "retry", "inspect_brk"]
    )]
    until_fail: Option<u32>,

    /// Run once, only one part of the files, to split them between machines
    #[arg(long, value_name = "INDEX/COUNT")]
    shard: Option<Shard>,

    /// Split by how long the files take, with a file from `milon merge --times`. Every part needs
    /// the same one
    #[arg(long, value_name = "FILE", requires = "shard")]
    shard_times: Option<PathBuf>,

    /// Run once, and keep the result in this folder for `milon merge`
    #[arg(long, value_name = "DIR")]
    save: Option<PathBuf>,

    /// Run once and write a JUnit report. Without it, `test.outputFile` decides
    #[arg(long, value_name = "FILE")]
    junit: Option<PathBuf>,

    /// Project folder
    #[arg(long, default_value = ".", value_name = "DIR")]
    root: PathBuf,

    /// Which code runs the tests
    #[arg(long, value_enum, default_value_t, value_name = "NAME")]
    engine: EngineName,

    /// Use this config file
    #[arg(short, long, value_name = "FILE")]
    config: Option<String>,

    /// Run only the projects with this name. `*` stands for any text, and `!` in front leaves
    /// the project out
    #[arg(long, value_name = "NAME")]
    project: Vec<String>,

    /// Leave out test files that match this glob too
    #[arg(long, value_name = "GLOB")]
    exclude: Vec<String>,

    /// Run only tests with these tags, such as `db && !slow`
    #[arg(long, alias = "tagsFilter", value_name = "TAGS")]
    tags_filter: Vec<String>,

    /// How many files run at the same time, as a number or a percentage
    #[arg(long, alias = "maxWorkers", value_name = "NUMBER")]
    max_workers: Option<String>,

    /// How long a test can take, in milliseconds. 0 is no limit
    #[arg(long, alias = "testTimeout", value_name = "MS")]
    test_timeout: Option<u64>,

    /// Run a failed test again, up to this many times
    #[arg(long, value_name = "NUMBER")]
    retry: Option<u32>,

    /// Hide what the tests print. With `passed-only`, show it for the ones that fail
    #[arg(long, value_name = "WHICH", num_args = 0..=1, require_equals = true, default_missing_value = "all")]
    silent: Option<Silent>,

    /// Pass when there is no test file
    #[arg(long, alias = "passWithNoTests")]
    pass_with_no_tests: bool,

    /// Run once, one file at a time and without time limits, and wait for a debugger
    #[arg(long, alias = "inspectBrk", value_name = "HOST:PORT", num_args = 0..=1, require_equals = true)]
    inspect_brk: Option<Option<String>>,

    /// Run once and measure coverage
    #[arg(long)]
    coverage: bool,

    /// Run once and print one JSON event per line
    #[arg(long)]
    json: bool,

    /// Run the tests in this environment, such as `jsdom`
    #[arg(long, value_name = "NAME")]
    environment: Option<String>,

    // Scripts that were written for Vitest use the ones below. `milon run` and `--junit` say the
    // same.
    #[arg(long = "run", hide = true)]
    once: bool,
    #[arg(long, hide = true, num_args = 0..=1, require_equals = true, default_missing_value = "true")]
    watch: Option<bool>,
    #[arg(long, alias = "reporters", hide = true)]
    reporter: Vec<String>,
    #[arg(long, aliases = ["outputFile", "outputFile.junit"], hide = true)]
    output_file: Option<PathBuf>,

    /// From `--coverage.name=value`, by the names of Vitest.
    #[arg(skip)]
    coverage_options: Map<String, Value>,
    /// From the flags in `CONFIG_FLAGS`, by the names of Vitest.
    #[arg(skip)]
    config_options: Map<String, Value>,
}

impl Options {
    fn runs_once(&self) -> bool {
        self.json
            || self.once
            || self.watch == Some(false)
            || self.coverage
            || self.update
            || self.junit.is_some()
            || self.shard.is_some()
            || self.changed.is_some()
            || self.since_last_run
            || self.until_fail.is_some()
            || self.inspect_brk.is_some()
            || self.save.is_some()
    }

    /// What Vitest calls these options.
    fn for_vitest(&self) -> Map<String, Value> {
        let mut options = self.config_options.clone();
        let mut set = |name: &str, value: Value| {
            let unset = value.is_null() || value.as_array().is_some_and(Vec::is_empty);
            if !unset {
                options.insert(name.into(), value);
            }
        };
        set("config", self.config.clone().into());
        set("project", self.project.clone().into());
        set("cliExclude", self.exclude.clone().into());
        set("tagsFilter", self.tags_filter.clone().into());
        set("maxWorkers", self.max_workers.clone().into());
        set("testTimeout", self.test_timeout.into());
        // A test that passes on its second try is what `--until-fail` looks for.
        set("retry", self.retry.or(self.until_fail.map(|_| 0)).into());
        set(
            "silent",
            match self.silent {
                None => Value::Null,
                Some(Silent::All) => true.into(),
                Some(Silent::PassedOnly) => "passed-only".into(),
            },
        );
        set(
            "passWithNoTests",
            self.pass_with_no_tests.then_some(true).into(),
        );
        set("environment", self.environment.clone().into());
        let mut coverage = self.coverage_options.clone();
        if let Some(since) = &self.changed {
            // The report has only the changed files too.
            let since = since.clone().map_or(Value::Bool(true), Value::String);
            coverage.entry("changed").or_insert(since);
        }
        if self.since_last_run || self.until_fail.is_some() {
            // Of a part of the tests it says nothing, and would miss every threshold. Of many
            // runs it says the same each time.
            coverage.insert("enabled".into(), false.into());
        }
        if !coverage.is_empty() {
            set("coverage", coverage.into());
        }
        if let Some(address) = &self.inspect_brk {
            set(
                "inspectBrk",
                match address {
                    None => true.into(),
                    // As text, it would be the name of a host.
                    Some(address) => address
                        .parse::<u16>()
                        .map_or_else(|_| address.clone().into(), Value::from),
                },
            );
            set("fileParallelism", false.into());
            set("testTimeout", 0.into());
            set("hookTimeout", 0.into());
        }
        options
    }

    /// `--reporter` takes the place of the reporters in the config, as in Vitest.
    fn reports(&self, config: Reports) -> Reports {
        // The same as `PRINTERS` in `reports.mjs`. milon prints by itself.
        const PRINTERS: [&str; 11] = [
            "default",
            "basic",
            "verbose",
            "dot",
            "tree",
            "minimal",
            "agent",
            "tap",
            "tap-flat",
            "hanging-process",
            "github-actions",
        ];
        let mut reports = config.clone();
        if !self.reporter.is_empty() {
            let mut names = self.reporter.clone();
            names.retain(|name| !PRINTERS.contains(&name.as_str()));
            reports = Reports {
                junit: None,
                ignored: names,
                // The options in the config still count.
                github_summary: self
                    .reporter
                    .iter()
                    .any(|name| name == "github-actions")
                    .then_some(config.github_summary != Some(false)),
            };
        }
        if let Some(file) = &self.output_file
            && (reports.junit.is_some() || reports.ignored.iter().any(|it| it == "junit"))
        {
            reports.junit = Some(file.to_string_lossy().into_owned());
        }
        if self.junit.is_some() || reports.junit.is_some() {
            reports.ignored.retain(|name| name != "junit");
        }
        reports
    }
}

/// Reads the flags, also in the ways that Vitest takes them and clap does not.
fn parse() -> Args {
    let all: Vec<_> = std::env::args_os().collect();
    let (words, config) = take_config(all.clone());
    let (mut words, mut coverage) = take_coverage(words);
    let mut args = parse_words(&words);
    // `milon --root x run`
    if let (None, Some(name)) = (&args.command, args.options.filters.first())
        && ["run", "related"].contains(&name.as_str())
        && !words.iter().any(|word| word == "--")
        && let Some(index) = words.iter().skip(1).position(|word| word == name.as_str())
    {
        let command = words.remove(index + 1);
        words.insert(1, command);
        args = parse_words(&words);
    }
    let options = match &mut args.command {
        Some(Mode::Run(options) | Mode::Related(options)) => options,
        // It has no such flags, and says so.
        Some(Mode::Merge(_)) => return parse_words(&all),
        None => &mut args.options,
    };
    if coverage.get("enabled") == Some(&true.into()) {
        // The same as `--coverage`, which only the process of the report needs to know.
        coverage.remove("enabled");
        options.coverage = true;
        // `clap` cannot compare them, because it never sees `--coverage`.
        for (is_on, name) in [
            (options.since_last_run, "--since-last-run"),
            (options.until_fail.is_some(), "--until-fail"),
        ] {
            if is_on {
                let text = format!("{name} measures no coverage. Leave out --coverage");
                Args::command()
                    .error(ErrorKind::ArgumentConflict, text)
                    .exit()
            }
        }
    }
    if coverage.get("enabled") == Some(&false.into()) {
        options.coverage = false;
    }
    options.coverage_options = coverage;
    options.config_options = config;
    args
}

fn parse_words(words: &[OsString]) -> Args {
    Args::try_parse_from(words).unwrap_or_else(|error| {
        if error.kind() == ErrorKind::UnknownArgument {
            let _ = error.print();
            eprintln!(
                "\nWhen it is a flag of Vitest, set it in the config of the project instead."
            );
            std::process::exit(EXIT_COULD_NOT_RUN.into());
        }
        error.exit()
    })
}

#[derive(Clone, Copy, PartialEq)]
enum Takes {
    /// On or off. `--globals false` is the same as `--no-globals`.
    Switch,
    Text,
    Number,
}

/// Flags of Vitest that scripts use and that only change the config.
const CONFIG_FLAGS: [(&str, Takes); 13] = [
    ("allowOnly", Takes::Switch),
    ("color", Takes::Switch),
    ("coverage", Takes::Switch),
    ("dir", Takes::Text),
    ("fileParallelism", Takes::Switch),
    ("globals", Takes::Switch),
    ("hookTimeout", Takes::Number),
    ("isolate", Takes::Switch),
    ("maxConcurrency", Takes::Number),
    ("mode", Takes::Text),
    ("pool", Takes::Text),
    ("sequence.shuffle", Takes::Switch),
    ("typecheck", Takes::Switch),
];

/// Takes the `CONFIG_FLAGS` out. As in Vitest, `--no-file-parallelism` and
/// `--fileParallelism=false` are the same.
fn take_config(words: Vec<OsString>) -> (Vec<OsString>, Map<String, Value>) {
    let mut left = Vec::new();
    let mut config = Map::new();
    let mut words = words.into_iter().peekable();
    while let Some(word) = words.next() {
        if word == "--" {
            left.push(word);
            left.extend(words);
            break;
        }
        let flag = word.to_str().and_then(|it| it.strip_prefix("--"));
        let (written, value) = match flag.map(|it| it.split_once('=').unwrap_or((it, ""))) {
            Some((name, "")) => (name, None),
            Some((name, value)) => (name, Some(value.to_owned())),
            None => ("", None),
        };
        let (name, on) = match written.strip_prefix("no-") {
            Some(name) => (name, false),
            None => (written, true),
        };
        let name = camel_case(name);
        let Some(&(name, takes)) = CONFIG_FLAGS.iter().find(|(it, _)| *it == name) else {
            left.push(word);
            continue;
        };
        let value = value.or_else(|| {
            let next = words.next_if(|next| match takes {
                Takes::Switch => next == "true" || next == "false",
                Takes::Text | Takes::Number => !next.to_string_lossy().starts_with('-'),
            })?;
            Some(next.to_string_lossy().into_owned())
        });
        let is_on = on == (value.as_deref() != Some("false"));
        let value = match (takes, value) {
            (Takes::Switch, _) => is_on.into(),
            (Takes::Text, Some(text)) => text.into(),
            (Takes::Number, Some(text)) if text.parse::<u64>().is_ok() => {
                text.parse::<u64>().unwrap_or_default().into()
            }
            _ => {
                let what = if takes == Takes::Number {
                    "a number"
                } else {
                    "a value"
                };
                Args::command()
                    .error(
                        ErrorKind::InvalidValue,
                        format!("--{written} needs {what}, such as --{written}=..."),
                    )
                    .exit()
            }
        };
        match name {
            "color" if !is_on => anstream::ColorChoice::Never.write_global(),
            "color" => {}
            // `take_coverage` reads it, together with the others of its kind.
            "coverage" => left.push(format!("--coverage.enabled={is_on}").into()),
            "sequence.shuffle" => {
                config.insert("sequence".into(), json!({ "shuffle": value }));
            }
            "typecheck" => {
                config.insert("typecheck".into(), json!({ "enabled": value }));
            }
            _ => {
                config.insert(name.into(), value);
            }
        }
    }
    (left, config)
}

/// Vitest takes `--file-parallelism` and `--fileParallelism`.
fn camel_case(name: &str) -> String {
    let mut parts = name.split('-');
    let first = parts.next().unwrap_or_default().to_owned();
    parts.fold(first, |name, part| {
        let (start, rest) = part.split_at(part.chars().next().map_or(0, char::len_utf8));
        name + &start.to_uppercase() + rest
    })
}

/// Takes `--coverage.name=value` out, because there are too many names to list.
fn take_coverage(words: Vec<OsString>) -> (Vec<OsString>, Map<String, Value>) {
    /// These need no value. After any other name, the next word is one.
    const SWITCHES: [&str; 11] = [
        "enabled",
        "clean",
        "cleanOnRerun",
        "reportOnFailure",
        "allowExternal",
        "skipFull",
        "excludeAfterRemap",
        "changed",
        "thresholds.100",
        "thresholds.perFile",
        "thresholds.autoUpdate",
    ];
    /// Vitest expects a list here, also of one.
    const LISTS: [&str; 4] = ["include", "exclude", "reporter", "ignoreClassMethods"];
    let mut left = Vec::new();
    let mut coverage = Map::new();
    let mut words = words.into_iter();
    while let Some(word) = words.next() {
        if word == "--" {
            left.push(word);
            left.extend(words);
            break;
        }
        let Some(option) = word.to_str().and_then(|it| it.strip_prefix("--coverage.")) else {
            left.push(word);
            continue;
        };
        let (name, value) = match option.split_once('=') {
            Some((name, value)) => (name, value.to_owned()),
            None if SWITCHES.contains(&option) => (option, "true".to_owned()),
            None => {
                let value = words.next().unwrap_or_default();
                (option, value.to_string_lossy().into_owned())
            }
        };
        let value = match value.as_str() {
            "true" => true.into(),
            "false" => false.into(),
            text => text
                .parse::<serde_json::Number>()
                .map_or(text.into(), Value::Number),
        };
        let (group, name) = match name.split_once('.') {
            Some((group, name)) => {
                let group = coverage
                    .entry(group)
                    .or_insert_with(|| Map::new().into())
                    .as_object_mut();
                (group, name)
            }
            None => (Some(&mut coverage), name),
        };
        let Some(group) = group else { continue };
        // Given twice, it is a list.
        match group.get_mut(name) {
            Some(Value::Array(values)) => values.push(value),
            Some(first) => *first = Value::Array(vec![first.take(), value]),
            None => {
                let list = LISTS.contains(&name);
                let value = if list { vec![value].into() } else { value };
                group.insert(name.to_owned(), value);
            }
        }
    }
    (left, coverage)
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Silent {
    All,
    PassedOnly,
}

#[derive(Clone, Copy, Default, clap::ValueEnum)]
enum EngineName {
    /// milon's own engine, with Vitest for the projects it does not cover yet
    #[default]
    Native,
    /// The Vitest installed in the project
    Vitest,
}

const EXIT_TESTS_FAILED: u8 = 1;
const EXIT_COULD_NOT_RUN: u8 = 2;
const EXIT_INTERRUPTED: u8 = 130;

/// When to say why milon did not end yet.
const SLOW_TEARDOWN: Duration = Duration::from_secs(5);

fn main() -> ExitCode {
    let args = parse();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the system can start an async runtime");
    let result = runtime.block_on(async {
        match args.command {
            Some(Mode::Run(options)) => run(options, false).await,
            Some(Mode::Related(options)) => run(options, true).await,
            Some(Mode::Merge(options)) => merge::merge(options).await,
            None if args.options.runs_once() || !is_interactive() => run(args.options, false).await,
            None => open(args.options).await,
        }
    });
    // On Windows, reads from the engine block a thread. If a process it left behind keeps
    // the pipe open, a normal shutdown would wait for that process.
    runtime.shutdown_background();
    match result {
        Ok(code) => code.into(),
        Err(message) => {
            report::error(&message);
            EXIT_COULD_NOT_RUN.into()
        }
    }
}

fn is_interactive() -> bool {
    stdin().is_terminal()
        && stdout().is_terminal()
        && std::env::var_os("CI").is_none()
        && milon_tui::has_room()
}

fn start(options: &Options, watch: bool) -> Result<Engine, String> {
    let root = &options.root;
    if !root.is_dir() {
        return Err(format!("{} is not a folder", root.display()));
    }
    let kind = match options.engine {
        EngineName::Native => Kind::Native,
        EngineName::Vitest => Kind::Vitest,
    };
    let shard_times = options.shard_times.as_deref().map(merge::Times::open);
    let shard_times = shard_times.transpose()?;
    let coverage_file = match &options.save {
        Some(folder) => Some(
            merge::prepare(folder, options.shard, shard_times.as_ref())
                .map_err(|error| format!("cannot write to {}: {error}", folder.display()))?,
        ),
        None => None,
    };
    let settings = Settings {
        coverage_file,
        watch,
        coverage: options.coverage,
        bail: options.bail,
        shard: options.shard,
        shard_times: shard_times.map(|it| it.path),
        options: options.for_vitest(),
        only_types: false,
        // The compiler says the same each time, and Vitest only starts it for the first run.
        without_types: options.until_fail.is_some(),
        since_last_run: options.since_last_run,
    };
    Engine::start(kind, root, settings).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => "Node.js was not found in PATH".to_owned(),
        _ => format!("could not start Node.js: {error}"),
    })
}

async fn open(options: Options) -> Result<u8, String> {
    let app = App::new(options.filters.clone(), options.test_name.clone());
    let no_color = matches!(
        anstream::ColorChoice::global(),
        anstream::ColorChoice::Never
    );
    let interrupted =
        milon_tui::run(|| start(&options, true), &options.root, app, no_color).await?;
    Ok(if interrupted { EXIT_INTERRUPTED } else { 0 })
}

/// With `related`, the filters are files, and the tests that load one of them run.
async fn run(mut args: Options, related: bool) -> Result<u8, String> {
    let chosen = if related {
        if args.since_last_run {
            return Err("use --since-last-run with `milon run`".into());
        }
        let files = std::mem::take(&mut args.filters);
        if files.is_empty() {
            return Err("name the files: milon related src/cart.ts".into());
        }
        Some(git::named(&args.root, &files)?)
    } else {
        match &args.changed {
            Some(since) => Some(git::changed(&args.root, since.as_deref())?),
            None => None,
        }
    };
    let mut engine = start(&args, false)?;
    let changed = match chosen {
        Some(chosen) => match chosen {
            Changed::Files(files) => Some(files),
            Changed::Everything(file) => {
                report::note(&format!("{file} changed, so every test runs."));
                None
            }
        },
        None => None,
    };

    let mut junit = args.junit.clone();
    let mut github_summary = false;
    let mut state = RunState::default();
    let mut events = Vec::new();
    let mut again = None;
    let mut round = 1;
    // What a run printed. With `--until-fail`, only the one that fails is worth reading.
    let mut held = Vec::new();
    let mut warned_of = HashSet::new();
    let mut cancelling = false;
    let mut terminated = pin!(terminated());
    // One for both loops. A new one in each turn would miss a Ctrl-C that comes between two.
    let mut interrupted = pin!(tokio::signal::ctrl_c());
    let outcome = loop {
        let event = tokio::select! {
            event = engine.next_event() => {
                let Some(event) = event else {
                    report::all(&held, &state);
                    return Err("the test engine stopped before the run finished".into());
                };
                event
            }
            () = &mut terminated => {
                // A CI ends a run that hangs like this, and then these lines are all there is.
                report::all(&held, &state);
                return Ok(EXIT_INTERRUPTED);
            }
            _ = &mut interrupted => {
                interrupted.set(tokio::signal::ctrl_c());
                // The second Ctrl-C does not wait. Dropping the engine kills it.
                if cancelling || state.phase == Phase::Idle {
                    report::all(&held, &state);
                    return Ok(EXIT_INTERRUPTED);
                }
                cancelling = true;
                report::note("Stopping. Press Ctrl-C again to force.");
                send(&mut engine, &Command::Cancel).await?;
                continue;
            }
        };

        state.apply(&event);
        if args.save.is_some() {
            let mut kept = event.clone();
            // `milon merge` does not get the flags of the parts.
            if let Event::Ready { reports, .. } = &mut kept {
                *reports = args.reports(reports.clone());
            }
            events.push(kept);
        }
        if args.json {
            report::json(&event);
        } else if args.until_fail.is_some()
            // A reason to change engines is worth reading in any run, but once.
            && !matches!(&event, Event::Warning { message } if warned_of.insert(message.clone()))
        {
            held.push(event.clone());
        } else {
            report::progress(&event, &state);
        }

        let finished = matches!(event, Event::RunFinished { .. });
        match event {
            Event::Ready { reports, .. } => {
                let reports = args.reports(reports);
                for name in &reports.ignored {
                    report::ignored(name);
                }
                // `milon merge` writes one for all parts.
                github_summary = reports.github_summary == Some(true) && args.save.is_none();
                junit = junit.or(reports.junit.map(PathBuf::from));
                let command = Command::Run {
                    files: vec![],
                    filters: args.filters.clone(),
                    changed: changed.clone(),
                    name_pattern: args.test_name.clone(),
                    update: args.update,
                };
                send(&mut engine, &command).await?;
                again = Some(command);
            }
            Event::Fatal { message } => {
                report::all(&held, &state);
                return Err(message);
            }
            _ => {}
        }
        if let Phase::Finished {
            mut outcome,
            duration_ms,
        } = state.phase
            && finished
        {
            if let Some(rounds) = args.until_fail
                && !state.files.is_empty()
            {
                // The run can end just before the engine hears about the Ctrl-C.
                if cancelling && outcome == Outcome::Passed {
                    outcome = Outcome::Interrupted;
                }
                if outcome == Outcome::Passed {
                    held.clear();
                    if !args.json {
                        report::round(&state, round, duration_ms);
                    }
                    if round < rounds
                        && let Some(command) = &again
                    {
                        round += 1;
                        send(&mut engine, command).await?;
                        continue;
                    }
                }
            }
            report::all(&held, &state);
            if !args.json && !state.files.is_empty() {
                if args.until_fail.is_none() || outcome != Outcome::Passed {
                    report::summary(&state, duration_ms);
                }
                if let Some(rounds) = args.until_fail {
                    report::rounds(outcome, round, rounds);
                }
                if report::in_github() {
                    let root = engine::real_path(&args.root).unwrap_or(args.root.clone());
                    report::github(&state, &root);
                    if github_summary {
                        report::github_summary(&state);
                    }
                }
            }
            break outcome;
        }
    };

    // An error waits for the teardown, which can have containers to stop.
    let written = junit.map_or(Ok(()), |path| {
        junit::write(&path, &state)
            .map_err(|error| format!("could not write {}: {error}", path.display()))
    });

    engine.request_shutdown().await;
    let mut slow = pin!(tokio::time::sleep(SLOW_TEARDOWN));
    let mut warned = false;
    loop {
        let event = tokio::select! {
            event = engine.next_event() => event,
            () = &mut terminated => return Ok(EXIT_INTERRUPTED),
            _ = &mut interrupted => return Ok(EXIT_INTERRUPTED),
            () = &mut slow, if !warned => {
                warned = true;
                report::note(milon_core::text::STILL_FINISHING);
                continue;
            }
        };
        let Some(event) = event else { break };
        if args.json {
            report::json(&event);
        } else {
            report::progress(&event, &state);
        }
        if let Event::Fatal { message } = event {
            return Err(message);
        }
    }

    written?;
    // Not before the teardown. When that fails, `milon merge` must miss this part.
    if let Some(folder) = &args.save
        && (outcome != Outcome::Passed || engine.exited_cleanly())
    {
        let times = args.shard_times.as_deref().map(merge::Times::open);
        merge::save(folder, args.shard, times.transpose()?.as_ref(), &events)
            .map_err(|error| format!("cannot write to {}: {error}", folder.display()))?;
    }
    if state.files.is_empty() && outcome == Outcome::Failed {
        return Err(match args.shard {
            Some(_) => {
                "no test files found in this part. There can be more parts than files".to_owned()
            }
            None => "no test files found".to_owned(),
        });
    }
    if state.files.is_empty() && (related || args.changed.is_some()) {
        // An empty run must not look like tests that passed.
        report::note("Nothing ran: no test file here is affected by the changes.");
    }
    if state.files.is_empty() && args.since_last_run && outcome == Outcome::Passed {
        report::note("Nothing ran: nothing changed since these tests passed.");
    }
    Ok(match outcome {
        Outcome::Passed if !engine.exited_cleanly() => {
            report::error("the tests passed, but the test engine failed while it shut down");
            EXIT_TESTS_FAILED
        }
        Outcome::Passed => 0,
        Outcome::Failed => EXIT_TESTS_FAILED,
        Outcome::Interrupted => EXIT_INTERRUPTED,
    })
}

async fn send(engine: &mut Engine, command: &Command) -> Result<(), String> {
    engine
        .send(command)
        .await
        .map_err(|error| format!("lost contact with the test engine: {error}"))
}
