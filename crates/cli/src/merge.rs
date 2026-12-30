//! Puts the parts of `--shard` together again, for `milon merge`.

use std::{
    collections::BTreeMap,
    fs,
    hash::{DefaultHasher, Hash, Hasher},
    io,
    path::{Path, PathBuf},
};

use milon_core::{engine::real_path, state::RunState, text::file_name};
use milon_protocol::{Event, Outcome, PROTOCOL_VERSION, Shard, UnhandledError};
use serde_json::{Value, json};

use crate::{EXIT_COULD_NOT_RUN, EXIT_TESTS_FAILED, junit, report};

#[derive(clap::Args)]
pub struct Merge {
    /// The folder that `--save` wrote to, with the files of every part
    folder: PathBuf,

    /// Write a JUnit report of all parts
    #[arg(long, value_name = "FILE")]
    junit: Option<PathBuf>,

    /// Write how long each file took, for `--shard-times`
    #[arg(long, value_name = "FILE")]
    times: Option<PathBuf>,

    /// Project folder
    #[arg(long, default_value = ".", value_name = "DIR")]
    root: PathBuf,

    /// Use this config file
    #[arg(short, long, value_name = "FILE")]
    config: Option<String>,
}

/// A file of `milon merge --times`.
pub struct Times {
    pub path: PathBuf,
    /// Changes with what the file says, and not with its line ends.
    print: String,
}

impl Times {
    /// A missing file is an error: with it on one machine only, some tests would run nowhere.
    pub fn open(path: &Path) -> Result<Self, String> {
        let wrong = |error: &dyn std::fmt::Display| {
            format!(
                "cannot read the times in {}: {error}. `milon merge --times` writes them",
                path.display()
            )
        };
        let text = fs::read_to_string(path).map_err(|error| wrong(&error))?;
        let times: BTreeMap<String, u64> =
            serde_json::from_str(&text).map_err(|error| wrong(&error))?;
        let mut hasher = DefaultHasher::new();
        times.hash(&mut hasher);
        Ok(Self {
            path: real_path(path).map_err(|error| wrong(&error))?,
            print: format!("{:016x}", hasher.finish()),
        })
    }

    fn write(path: &Path, state: &RunState) -> io::Result<()> {
        let times: BTreeMap<_, _> = state
            .files
            .iter()
            .map(|(id, file)| (file_name(id), file.duration_ms().round() as u64))
            .collect();
        fs::write(path, serde_json::to_string_pretty(&times)? + "\n")
    }
}

fn name(shard: Option<Shard>, kind: &str) -> String {
    let (index, count) = shard.map_or((1, 1), |it| (it.index, it.count));
    format!("milon-{index}-{count}.{kind}")
}

/// The first line of a part.
fn head(shard: Option<Shard>, measured: bool, times: Option<&str>) -> String {
    let (index, count) = shard.map_or((1, 1), |it| (it.index, it.count));
    json!({ "protocol": PROTOCOL_VERSION, "index": index, "count": count, "coverage": measured, "times": times })
        .to_string()
}

/// Makes room for this part. Returns the file for its coverage.
pub fn prepare(folder: &Path, shard: Option<Shard>, times: Option<&Times>) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let folder = real_path(folder)?;
    let part = folder.join(name(shard, "jsonl"));
    if part.is_file() {
        // A second run started, and the parts of the first one must not count in it.
        for entry in fs::read_dir(&folder)? {
            let path = entry?.path();
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            if file.starts_with("milon-")
                && (file.ends_with(".jsonl") || file.ends_with(".coverage.json"))
            {
                fs::remove_file(&path)?;
            }
        }
    }
    // Without results, so that `milon merge` knows when this part does not get to its end.
    fs::write(part, head(shard, false, times.map(|it| &*it.print)))?;
    Ok(folder.join(name(shard, "coverage.json")))
}

pub fn save(
    folder: &Path,
    shard: Option<Shard>,
    times: Option<&Times>,
    events: &[Event],
) -> io::Result<()> {
    // The folder of the coverage report can hold this one, and is emptied before the tests.
    fs::create_dir_all(folder)?;
    let measured = folder.join(name(shard, "coverage.json")).is_file();
    let mut text = head(shard, measured, times.map(|it| &*it.print));
    for event in events {
        text += "\n";
        text += &serde_json::to_string(event)?;
    }
    fs::write(folder.join(name(shard, "jsonl")), text)
}

struct Part {
    index: usize,
    count: usize,
    /// Whether it kept its coverage in a file of its own.
    measured: bool,
    /// Which times it was split by.
    times: Option<String>,
    events: Vec<Event>,
}

impl Part {
    /// There can be more parts than files.
    fn has_files(&self) -> bool {
        self.events
            .iter()
            .any(|event| matches!(event, Event::RunStarted { files, .. } if !files.is_empty()))
    }

    fn passed(&self) -> bool {
        self.events.iter().any(|event| {
            matches!(event, Event::RunFinished { outcome, .. } if *outcome == Outcome::Passed)
        })
    }
}

fn read(path: &Path) -> Result<Part, String> {
    let wrong = |error: &dyn std::fmt::Display| format!("cannot read {}: {error}", path.display());
    let text = fs::read_to_string(path).map_err(|error| wrong(&error))?;
    let mut lines = text.lines();
    let head: Value =
        serde_json::from_str(lines.next().unwrap_or_default()).map_err(|error| wrong(&error))?;
    // Before the first line had it, there was only this version.
    if head
        .get("protocol")
        .is_some_and(|it| *it != PROTOCOL_VERSION)
    {
        return Err(format!(
            "{} is from another version of milon. Use the same one for every part",
            path.display()
        ));
    }
    let number = |name: &str| head[name].as_u64().and_then(|it| usize::try_from(it).ok());
    let events = lines.map(serde_json::from_str).collect::<Result<_, _>>();
    Ok(Part {
        index: number("index").ok_or_else(|| wrong(&"it is not from --save"))?,
        count: number("count").ok_or_else(|| wrong(&"it is not from --save"))?,
        measured: head["coverage"] == true,
        times: head["times"].as_str().map(str::to_owned),
        events: events.map_err(|error| wrong(&error))?,
    })
}

/// All parts in order. A missing one would look like tests that passed.
fn read_all(folder: &Path) -> Result<Vec<Part>, String> {
    let entries = fs::read_dir(folder)
        .map_err(|error| format!("cannot read {}: {error}", folder.display()))?;
    let mut parts = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| path.extension().is_some_and(|it| it == "jsonl"))
        .map(|path| read(&path))
        .collect::<Result<Vec<_>, _>>()?;
    parts.sort_by_key(|part| part.index);
    let Some(count) = parts.first().map(|part| part.count) else {
        return Err(format!(
            "no results in {}. Run each part with --save first",
            folder.display()
        ));
    };
    if parts.iter().any(|part| part.count != count) {
        return Err(format!(
            "{} has parts of different runs. Empty it before the first part",
            folder.display()
        ));
    }
    if parts.iter().any(|part| part.times != parts[0].times) {
        return Err(
            "the parts were split by different times, so some tests may have run in none of them. \
             Give every part the same file with --shard-times"
                .into(),
        );
    }
    if let Some(missing) = (1..=count).find(|index| parts.iter().all(|part| part.index != *index)) {
        return Err(format!("part {missing}/{count} is missing"));
    }
    Ok(parts)
}

/// The same events as if one engine had run all parts.
fn replay(parts: Vec<Part>) -> Result<(RunState, Outcome, f64), String> {
    let mut state = RunState::default();
    // No file is fine with `--changed` or `passWithNoTests`, where the parts passed too.
    let nothing_to_run = parts.iter().any(Part::passed);
    let (mut worst, mut longest) = (Outcome::Passed, 0.0_f64);
    let mut problems: Vec<UnhandledError> = vec![];
    for (at, part) in parts.into_iter().enumerate() {
        let mut ended = false;
        let has_files = part.has_files();
        for mut event in part.events {
            match &mut event {
                Event::RunStarted { joins, .. } => *joins |= at > 0,
                Event::RunFinished {
                    outcome,
                    duration_ms,
                    errors,
                } => {
                    ended = true;
                    longest = longest.max(*duration_ms);
                    let empty = !has_files && errors.is_empty();
                    worst = match (worst, *outcome) {
                        (Outcome::Interrupted, _) | (_, Outcome::Interrupted) => {
                            Outcome::Interrupted
                        }
                        (_, Outcome::Failed) if !empty => Outcome::Failed,
                        (worst, _) => worst,
                    };
                    problems.append(errors);
                    continue;
                }
                Event::Ready { .. } => continue,
                _ => {}
            }
            state.apply(&event);
            report::progress(&event, &state);
        }
        if !ended {
            return Err(format!("part {}/{} did not finish", part.index, part.count));
        }
    }
    if state.files.is_empty() && !nothing_to_run {
        return Err("no test files found in any part".into());
    }
    state.apply(&Event::RunFinished {
        outcome: worst,
        duration_ms: longest,
        errors: problems,
    });
    Ok((state, worst, longest))
}

/// The coverage files to put together. Without one of them, thresholds would count too little.
fn coverage(folder: &Path, parts: &[Part]) -> Result<Vec<PathBuf>, String> {
    let mut files = vec![];
    if !parts.iter().any(|part| part.measured) {
        return Ok(files);
    }
    for part in parts {
        let (index, count) = (part.index, part.count);
        if part.measured {
            let path = folder.join(name(Some(Shard { index, count }), "coverage.json"));
            files.push(real_path(&path).map_err(|error| {
                format!("cannot read the coverage in {}: {error}", path.display())
            })?);
        } else if part.has_files() && part.passed() {
            return Err(format!(
                "part {index}/{count} has no coverage, but others do. Run every part with --coverage"
            ));
        } else if part.has_files() {
            // Parts that failed leave none, unless `coverage.reportOnFailure` is set.
            report::note("No coverage report, because a part that failed did not keep its own.");
            return Ok(vec![]);
        }
    }
    Ok(files)
}

pub async fn merge(args: Merge) -> Result<u8, String> {
    let parts = read_all(&args.folder)?;
    let files = coverage(&args.folder, &parts)?;
    let github_summary = parts
        .iter()
        .flat_map(|part| &part.events)
        .any(|event| matches!(event, Event::Ready { reports, .. } if reports.github_summary == Some(true)));
    let (state, outcome, duration) = replay(parts)?;
    if state.files.is_empty() {
        report::note("Nothing ran: no part had a test file to run.");
    } else {
        report::summary(&state, duration);
        if github_summary && report::in_github() {
            report::github_summary(&state);
        }
    }
    if let Some(path) = &args.junit {
        junit::write(path, &state)
            .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    }
    if let Some(path) = &args.times {
        Times::write(path, &state)
            .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    }
    let mut covered = true;
    if !files.is_empty() {
        let mut options = serde_json::Map::new();
        if let Some(config) = args.config {
            options.insert("config".into(), config.into());
        }
        covered = milon_core::engine::merge_coverage(&args.root, &options, &files, |event| {
            report::progress(&event, &state);
        })
        .await?;
    }
    Ok(match outcome {
        Outcome::Passed if covered => 0,
        Outcome::Passed | Outcome::Failed => EXIT_TESTS_FAILED,
        Outcome::Interrupted => EXIT_COULD_NOT_RUN,
    })
}
