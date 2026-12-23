//! Puts the parts of `--shard` together again, for `milon merge`.

use std::{
    fs, io,
    path::{Path, PathBuf},
};

use milon_core::{engine::real_path, state::RunState};
use milon_protocol::{Event, Outcome, Shard, UnhandledError};
use serde_json::{Value, json};

use crate::{EXIT_COULD_NOT_RUN, EXIT_TESTS_FAILED, junit, report};

#[derive(clap::Args)]
pub struct Merge {
    /// The folder that `--save` wrote to, with the files of every part
    folder: PathBuf,

    /// Write a JUnit report of all parts
    #[arg(long, value_name = "FILE")]
    junit: Option<PathBuf>,

    /// Project folder
    #[arg(long, default_value = ".", value_name = "DIR")]
    root: PathBuf,

    /// Use this config file
    #[arg(short, long, value_name = "FILE")]
    config: Option<String>,
}

fn name(shard: Option<Shard>, kind: &str) -> String {
    let (index, count) = shard.map_or((1, 1), |it| (it.index, it.count));
    format!("milon-{index}-{count}.{kind}")
}

/// Makes room for this part. Returns the file for its coverage.
pub fn prepare(folder: &Path, shard: Option<Shard>) -> io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let folder = real_path(folder)?;
    let coverage = folder.join(name(shard, "coverage.json"));
    // Those of an earlier run must not count, when this one does not get to its end.
    for path in [&coverage, &folder.join(name(shard, "jsonl"))] {
        match fs::remove_file(path) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => return Err(error),
            _ => {}
        }
    }
    Ok(coverage)
}

pub fn save(folder: &Path, shard: Option<Shard>, events: &[Event]) -> io::Result<()> {
    let (index, count) = shard.map_or((1, 1), |it| (it.index, it.count));
    let mut text = json!({ "index": index, "count": count }).to_string();
    for event in events {
        text += "\n";
        text += &serde_json::to_string(event)?;
    }
    fs::write(folder.join(name(shard, "jsonl")), text)
}

struct Part {
    index: usize,
    count: usize,
    events: Vec<Event>,
}

fn read(path: &Path) -> Result<Part, String> {
    let wrong = |error: &dyn std::fmt::Display| format!("cannot read {}: {error}", path.display());
    let text = fs::read_to_string(path).map_err(|error| wrong(&error))?;
    let mut lines = text.lines();
    let head: Value =
        serde_json::from_str(lines.next().unwrap_or_default()).map_err(|error| wrong(&error))?;
    let number = |name: &str| head[name].as_u64().and_then(|it| usize::try_from(it).ok());
    let events = lines.map(serde_json::from_str).collect::<Result<_, _>>();
    Ok(Part {
        index: number("index").ok_or_else(|| wrong(&"it is not from --save"))?,
        count: number("count").ok_or_else(|| wrong(&"it is not from --save"))?,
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
    if let Some(missing) = (1..=count).find(|index| parts.iter().all(|part| part.index != *index)) {
        return Err(format!("part {missing}/{count} is missing"));
    }
    Ok(parts)
}

/// The same events as if one engine had run all parts.
fn replay(parts: Vec<Part>) -> Result<(RunState, Outcome, f64), String> {
    let mut state = RunState::default();
    let (mut worst, mut longest) = (Outcome::Passed, 0.0_f64);
    let mut problems: Vec<UnhandledError> = vec![];
    for (at, part) in parts.into_iter().enumerate() {
        let mut ended = false;
        let has_files = part
            .events
            .iter()
            .any(|event| matches!(event, Event::RunStarted { files, .. } if !files.is_empty()));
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
                    // There can be more parts than files.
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
    if state.files.is_empty() {
        return Err("no test files found in any part".into());
    }
    state.apply(&Event::RunFinished {
        outcome: worst,
        duration_ms: longest,
        errors: problems,
    });
    Ok((state, worst, longest))
}

pub async fn merge(args: Merge) -> Result<u8, String> {
    let parts = read_all(&args.folder)?;
    let coverage: Vec<_> = parts
        .iter()
        .map(|part| {
            let shard = Shard {
                index: part.index,
                count: part.count,
            };
            args.folder.join(name(Some(shard), "coverage.json"))
        })
        .collect();
    let (state, outcome, duration) = replay(parts)?;
    report::summary(&state, duration);
    if let Some(path) = &args.junit {
        junit::write(path, &state)
            .map_err(|error| format!("could not write {}: {error}", path.display()))?;
    }
    let measured: Vec<_> = coverage.iter().filter(|path| path.is_file()).collect();
    let mut covered = true;
    if measured.len() == coverage.len() {
        let files = measured
            .iter()
            .map(|path| real_path(path))
            .collect::<Result<Vec<_>, _>>()
            .map_err(|error| format!("cannot read the coverage: {error}"))?;
        let mut options = serde_json::Map::new();
        if let Some(config) = args.config {
            options.insert("config".into(), config.into());
        }
        covered = milon_core::engine::merge_coverage(&args.root, &options, &files, |event| {
            report::progress(&event, &state);
        })
        .await?;
    } else if !measured.is_empty() {
        // Parts that failed leave none, unless `coverage.reportOnFailure` is set.
        report::note("No coverage report, because some parts did not measure it.");
    }
    Ok(match outcome {
        Outcome::Passed if covered => 0,
        Outcome::Passed | Outcome::Failed => EXIT_TESTS_FAILED,
        Outcome::Interrupted => EXIT_COULD_NOT_RUN,
    })
}
