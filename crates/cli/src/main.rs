mod git;
mod junit;
mod report;

use std::{
    io::{IsTerminal, stdin, stdout},
    path::PathBuf,
    pin::pin,
    process::ExitCode,
    time::Duration,
};

use clap::Parser;
use milon_core::{
    engine::{Engine, Kind, terminated},
    state::{Phase, RunState},
};
use milon_protocol::{Command, Event, Outcome, Settings, Shard};
use milon_tui::app::App;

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
}

#[derive(clap::Args)]
struct Options {
    /// Run only files whose path contains one of these
    filters: Vec<String>,

    /// Run only tests whose full name matches this regular expression
    #[arg(short = 't', long = "test-name", value_name = "PATTERN")]
    test_name: Option<String>,

    /// Write new and changed snapshots, then exit
    #[arg(short, long)]
    update: bool,

    /// Stop after this many failed tests
    #[arg(long, value_name = "NUMBER")]
    bail: Option<usize>,

    /// Run once, only the tests affected by what is not committed. With a branch or commit,
    /// also by the commits since then
    #[arg(long, value_name = "REF", num_args = 0..=1, require_equals = true)]
    changed: Option<Option<String>>,

    /// Run once, only one part of the files, to split them between machines
    #[arg(long, value_name = "INDEX/COUNT")]
    shard: Option<Shard>,

    /// Run once and write a JUnit report. Without it, `test.outputFile` decides
    #[arg(long, value_name = "FILE")]
    junit: Option<PathBuf>,

    /// Project folder
    #[arg(long, default_value = ".", value_name = "DIR")]
    root: PathBuf,

    /// Which code runs the tests
    #[arg(long, value_enum, default_value_t, value_name = "NAME")]
    engine: EngineName,

    /// Run once and measure coverage, with Vitest's own engine
    #[arg(long)]
    coverage: bool,

    /// Run once and print one JSON event per line
    #[arg(long)]
    json: bool,
}

impl Options {
    fn runs_once(&self) -> bool {
        self.json
            || self.coverage
            || self.update
            || self.junit.is_some()
            || self.shard.is_some()
            || self.changed.is_some()
    }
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
    let args = Args::parse();
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .expect("the system can start an async runtime");
    let result = runtime.block_on(async {
        match args.command {
            Some(Mode::Run(options)) => run(options).await,
            None if args.options.runs_once() || !is_interactive() => run(args.options).await,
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
        _ if options.coverage => Kind::Coverage,
        EngineName::Native => Kind::Native,
        EngineName::Vitest => Kind::Vitest,
    };
    let settings = Settings {
        watch,
        bail: options.bail,
        shard: options.shard,
    };
    Engine::start(kind, root, settings).map_err(|error| match error.kind() {
        std::io::ErrorKind::NotFound => "Node.js was not found in PATH".to_owned(),
        _ => format!("could not start Node.js: {error}"),
    })
}

async fn open(options: Options) -> Result<u8, String> {
    let app = App::new(options.filters.clone(), options.test_name.clone());
    milon_tui::run(|| start(&options, true), &options.root, app).await?;
    Ok(0)
}

async fn run(args: Options) -> Result<u8, String> {
    let mut engine = start(&args, false)?;
    let changed = match &args.changed {
        Some(since) => match git::changed(&args.root, since.as_deref())? {
            Changed::Files(files) => Some(files),
            Changed::Everything(file) => {
                report::note(&format!("{file} changed, so every test runs."));
                None
            }
        },
        None => None,
    };

    let mut junit = args.junit.clone();
    let mut state = RunState::default();
    let mut cancelling = false;
    let mut terminated = pin!(terminated());
    let outcome = loop {
        let event = tokio::select! {
            event = engine.next_event() => {
                event.ok_or("the test engine stopped before the run finished")?
            }
            () = &mut terminated => return Ok(EXIT_INTERRUPTED),
            _ = tokio::signal::ctrl_c() => {
                // The second Ctrl-C does not wait. Dropping the engine kills it.
                if cancelling || state.phase == Phase::Idle {
                    return Ok(EXIT_INTERRUPTED);
                }
                cancelling = true;
                report::note("Stopping. Press Ctrl-C again to force.");
                send(&mut engine, &Command::Cancel).await?;
                continue;
            }
        };

        state.apply(&event);
        if args.json {
            report::json(&event);
        } else {
            report::progress(&event, &state);
        }

        match event {
            Event::Ready { reports, .. } => {
                for name in &reports.ignored {
                    if name != "junit" || junit.is_none() {
                        report::ignored(name);
                    }
                }
                junit = junit.or(reports.junit.map(PathBuf::from));
                let command = Command::Run {
                    files: vec![],
                    filters: args.filters.clone(),
                    changed: changed.clone(),
                    name_pattern: args.test_name.clone(),
                    update: args.update,
                };
                send(&mut engine, &command).await?;
            }
            Event::Fatal { message } => return Err(message),
            _ => {}
        }
        if let Phase::Finished {
            outcome,
            duration_ms,
        } = state.phase
        {
            if !args.json && !state.files.is_empty() {
                report::summary(&state, duration_ms);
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
            _ = tokio::signal::ctrl_c() => return Ok(EXIT_INTERRUPTED),
            () = &mut slow, if !warned => {
                warned = true;
                report::note("The tests ended. Waiting for the teardown of globalSetup.");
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
    if state.files.is_empty() && outcome == Outcome::Failed {
        return Err(match args.shard {
            Some(_) => {
                "no test files found in this part. There can be more parts than files".to_owned()
            }
            None => "no test files found".to_owned(),
        });
    }
    if state.files.is_empty() && args.changed.is_some() {
        // An empty run must not look like tests that passed.
        report::note("Nothing ran: no test file here is affected by the changes.");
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
