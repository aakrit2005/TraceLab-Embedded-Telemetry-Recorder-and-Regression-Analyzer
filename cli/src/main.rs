use clap::{value_parser, Arg, ArgAction, ArgMatches, Command};
use serde_json::json;
use std::io::ErrorKind;
use std::path::PathBuf;
use std::process::ExitCode;
use tracelab_core::record::{
    read_recording, read_window, read_with_library, write_recording, Session, PROFILE,
};
use tracelab_core::{
    chunk, compare_parsed, inconclusive, parse, simulate, Fault, Kind, Report, Scenario, Verdict,
};

fn fail(code: u8, error: impl std::fmt::Display) -> ExitCode {
    eprintln!("{error}");
    ExitCode::from(code)
}

pub fn dispatch(report: Report) -> ExitCode {
    match serde_json::to_string(&report) {
        Ok(json) => println!("{json}"),
        Err(error) => return fail(74, error),
    }
    match report.verdict {
        Verdict::Pass => ExitCode::SUCCESS,
        Verdict::Regression => ExitCode::from(1),
        Verdict::Inconclusive => ExitCode::from(2),
    }
}

fn main() -> ExitCode {
    let path = |name| {
        Arg::new(name)
            .required(true)
            .value_parser(value_parser!(PathBuf))
    };
    let bound = |name| {
        Arg::new(name)
            .long(name)
            .required(true)
            .value_parser(value_parser!(u64))
    };
    let command = Command::new("tracelab")
        .subcommand_required(true)
        .disable_help_subcommand(true)
        .subcommand(
            Command::new("simulate")
                .about("Write a simulated capture")
                .arg(
                    Arg::new("seed")
                        .long("seed")
                        .required(true)
                        .value_parser(value_parser!(u64)),
                )
                .arg(
                    Arg::new("fault")
                        .long("fault")
                        .action(ArgAction::Append)
                        .value_parser(value_parser!(Fault)),
                )
                .arg(
                    Arg::new("horizon-us")
                        .long("horizon-us")
                        .value_parser(value_parser!(u64)),
                )
                .arg(path("out").long("out")),
        )
        .subcommand(
            Command::new("inspect")
                .about("Summarize a recording")
                .arg(path("PATH")),
        )
        .subcommand(
            Command::new("seek")
                .about("Read events in file order for host times [start-us, end-us)")
                .arg(path("PATH"))
                .arg(bound("start-us"))
                .arg(bound("end-us")),
        )
        .subcommand(
            Command::new("compare")
                .about("Compare two recordings")
                .arg(path("BASELINE"))
                .arg(path("CANDIDATE")),
        );
    let matches = match command.try_get_matches_from(std::env::args_os()) {
        Ok(matches) => matches,
        Err(error) => {
            let _ = error.print();
            return if error.kind() == clap::error::ErrorKind::DisplayHelp {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(64)
            };
        }
    };
    let (name, args) = matches.subcommand().unwrap();
    match name {
        "simulate" => run_simulator(args),
        "inspect" => inspect(args),
        "seek" => seek(args),
        "compare" => compare(args),
        _ => unreachable!(),
    }
}

fn run_simulator(args: &ArgMatches) -> ExitCode {
    let seed = *args.get_one::<u64>("seed").unwrap();
    let out = args.get_one::<PathBuf>("out").unwrap();
    let mut scenario = Scenario {
        seed,
        faults: args
            .get_many::<Fault>("fault")
            .into_iter()
            .flatten()
            .copied()
            .collect(),
        ..Scenario::default()
    };
    if let Some(&horizon) = args.get_one::<u64>("horizon-us") {
        scenario.horizon_us = horizon;
    }
    let sim = match simulate(&scenario) {
        Ok(sim) => sim,
        Err(e) => return fail(64, e),
    };
    let blocks = chunk(&sim, 4096);
    let input: Vec<_> = blocks.iter().map(|(t, b)| (*t, b.as_slice())).collect();
    let parsed = parse(&input, sim.end_us);
    let faults = args
        .get_raw("fault")
        .into_iter()
        .flatten()
        .map(|v| v.to_string_lossy())
        .collect::<Vec<_>>()
        .join(",");
    let session = Session {
        source: format!("simulator seed={seed} faults={faults}"),
    };
    if let Err(e) = write_recording(out, &parsed, &session) {
        return fail(74, e);
    }
    println!(
        "{}",
        json!({"recording":out.to_string_lossy(),"events":parsed.raws.len()})
    );
    ExitCode::SUCCESS
}

fn read_error(e: std::io::Error) -> ExitCode {
    let code = if e.kind() == ErrorKind::NotFound {
        66
    } else {
        65
    };
    fail(code, e)
}

fn seek(args: &ArgMatches) -> ExitCode {
    let path = args.get_one::<PathBuf>("PATH").unwrap();
    let start = *args.get_one::<u64>("start-us").unwrap();
    let end = *args.get_one::<u64>("end-us").unwrap();
    if start > end {
        return fail(64, "start is after end");
    }
    let (session, p) = match read_window(path, start, end) {
        Ok(data) => data,
        Err(e) => return read_error(e),
    };
    let diagnostics: Vec<_> = p
        .diagnostics
        .iter()
        .map(|d| json!({"arrival":d.arrival, "host_us":d.host_us, "reason":d.reason, "raw":d.raw}))
        .collect();
    println!(
        "{}",
        json!({
            "session":session, "raws":p.raws, "diagnostics":diagnostics,
            "dropped_diagnostics":p.dropped_diagnostics
        })
    );
    ExitCode::SUCCESS
}

fn inspect(args: &ArgMatches) -> ExitCode {
    let path = args.get_one::<PathBuf>("PATH").unwrap();
    let (library, session, p) = match read_with_library(path) {
        Ok(data) => data,
        Err(e) => return read_error(e),
    };
    let mut counts = std::collections::BTreeMap::new();
    for raw in &p.raws {
        let name = match raw.kind {
            Kind::Boot => "Boot",
            Kind::SensorReady => "SensorReady",
            Kind::Reading { .. } => "Reading",
            Kind::Timeout { .. } => "Timeout",
            Kind::CaptureStatus(_) => "CaptureStatus",
        };
        *counts.entry(name).or_insert(0) += 1;
    }
    let first = p
        .diagnostics
        .first()
        .filter(|d| d.arrival == 0)
        .map(|d| d.host_us)
        .or_else(|| p.raws.first().map(|r| r.host_us));
    let last = p
        .diagnostics
        .last()
        .filter(|d| d.arrival + 1 == p.raws.len() + p.diagnostics.len())
        .map(|d| d.host_us)
        .or_else(|| p.raws.last().map(|r| r.host_us));
    println!(
        "{}",
        json!({
            "profile":PROFILE, "library":library, "session":session, "events":counts,
            "diagnostics":p.diagnostics.len(), "dropped":p.dropped_diagnostics,
            "first_host_us":first, "last_host_us":last
        })
    );
    ExitCode::SUCCESS
}

fn compare(args: &ArgMatches) -> ExitCode {
    let a = read_recording(args.get_one::<PathBuf>("BASELINE").unwrap());
    let b = read_recording(args.get_one::<PathBuf>("CANDIDATE").unwrap());
    match (a, b) {
        (Err(e), _) | (_, Err(e)) if e.kind() == ErrorKind::NotFound => fail(66, e),
        (Err(e), _) => dispatch(inconclusive(format!("baseline recording: {e}"))),
        (_, Err(e)) => dispatch(inconclusive(format!("candidate recording: {e}"))),
        (Ok((_, a)), Ok((_, b))) => dispatch(compare_parsed(&a, &b)),
    }
}
