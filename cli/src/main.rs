use std::process::ExitCode;
use tracelab_core::{Report, Verdict};

pub fn dispatch(report: Report) -> ExitCode {
    match serde_json::to_string(&report) {
        Ok(json) => println!("{json}"),
        Err(error) => {
            eprintln!("Could not serialize report: {error}");
            return ExitCode::from(74);
        }
    }
    match report.verdict {
        Verdict::Pass => ExitCode::SUCCESS,
        Verdict::Regression => ExitCode::from(1),
        Verdict::Inconclusive => ExitCode::from(2),
    }
}

#[cfg(not(test))]
fn main() -> ExitCode {
    eprintln!("no input source in this build");
    ExitCode::from(64)
}
