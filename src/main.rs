#![forbid(unsafe_code)]

mod events;
mod mock;
mod runtime;

use std::{env, fmt, io, io::Write, process::ExitCode, time::Duration};

use clap::{Parser, Subcommand};

use events::{Event, SequencedEvent};
use mock::Scenario;

const INTERRUPTED: u8 = 4;

#[derive(Parser)]
#[command(
    version,
    about = "Local-first AI coding workflow runtime (M0 mock foundation)"
)]
struct Cli {
    #[command(subcommand)]
    command: Command,
}

#[derive(Subcommand)]
enum Command {
    /// Check the local executable and report the available execution mode.
    Doctor,
    /// Run a bundled mock fixture locally.
    MockRun {
        #[arg(value_enum)]
        scenario: Scenario,
        /// Deadline for child exit and pipe draining, in milliseconds.
        #[arg(long, default_value_t = 5_000, value_parser = clap::value_parser!(u64).range(1..=60_000))]
        timeout_ms: u64,
        /// Emit versioned JSONL events to stdout.
        #[arg(long)]
        json: bool,
    },
    #[command(hide = true)]
    MockFixture {
        #[arg(value_enum)]
        scenario: Scenario,
    },
}

fn main() -> ExitCode {
    match Cli::parse().command {
        Command::Doctor => match doctor(&mut io::stdout().lock()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => report_error("doctor", error),
        },
        Command::MockRun {
            scenario,
            timeout_ms,
            json,
        } => mock_run(scenario, Duration::from_millis(timeout_ms), json),
        Command::MockFixture { scenario } => match mock::fixture(scenario) {
            Ok(status) => ExitCode::from(status),
            Err(error) => report_error("mock fixture", error),
        },
    }
}

fn doctor(output: &mut impl Write) -> io::Result<()> {
    if !env::current_exe()?.metadata()?.is_file() {
        return Err(io::Error::other("current executable is not a file"));
    }
    writeln!(output, "Orqweave {}", env!("CARGO_PKG_VERSION"))?;
    writeln!(
        output,
        "Platform: {} ({})",
        env::consts::OS,
        env::consts::ARCH
    )?;
    writeln!(output, "Executable: available")?;
    writeln!(output, "Execution mode: local mock fixtures only")
}

fn mock_run(scenario: Scenario, deadline: Duration, json: bool) -> ExitCode {
    let reactor = match tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
    {
        Ok(reactor) => reactor,
        Err(error) => return report_error("could not initialize the mock runtime", error),
    };
    let result = reactor.block_on(mock::run(scenario, deadline));
    // On Windows an outstanding Tokio pipe read can wait on an inherited writer.
    reactor.shutdown_timeout(Duration::from_secs(2));

    let events = match result {
        Ok(events) => events,
        Err(error) if error.is_cancelled() => vec![Event::Cancelled {
            message: error.to_string(),
        }],
        Err(error) => vec![Event::Failed {
            message: error.to_string(),
        }],
    };
    if let Err(error) = render(
        &events,
        json,
        &mut io::stdout().lock(),
        &mut io::stderr().lock(),
    ) {
        return report_error("could not write mock results", error);
    }
    match events.last() {
        Some(Event::Completed) => ExitCode::SUCCESS,
        Some(Event::Cancelled { .. }) => ExitCode::from(INTERRUPTED),
        _ => ExitCode::FAILURE,
    }
}

fn render(
    events: &[Event],
    json: bool,
    stdout: &mut impl Write,
    stderr: &mut impl Write,
) -> io::Result<()> {
    for (index, event) in events.iter().enumerate() {
        if json {
            let record = serde_json::to_string(&SequencedEvent::new(index + 1, event))?;
            write_json_line(stdout, &record)?;
        }
        match event {
            Event::Failed { message } => {
                writeln!(stderr, "mock run failed: {}", message.escape_debug())?
            }
            Event::Cancelled { message } => {
                writeln!(stderr, "mock run interrupted: {}", message.escape_debug())?
            }
            Event::Started if !json => writeln!(stdout, "Mock run started.")?,
            Event::OutputDelta { text } if !json => writeln!(stdout, "{}", text.escape_debug())?,
            Event::Completed if !json => writeln!(stdout, "Mock run completed.")?,
            _ => {}
        }
    }
    stdout.flush()?;
    stderr.flush()
}

fn write_json_line(output: &mut impl Write, json: &str) -> io::Result<()> {
    // Serde already escapes C0 controls. Escape any remaining terminal controls as JSON.
    let mut start = 0;
    for (offset, character) in json
        .char_indices()
        .filter(|(_, character)| character.is_control())
    {
        output.write_all(&json.as_bytes()[start..offset])?;
        write!(output, "\\u{:04x}", u32::from(character))?;
        start = offset + character.len_utf8();
    }
    writeln!(output, "{}", &json[start..])
}

fn report_error(context: &str, error: impl fmt::Display) -> ExitCode {
    let _ = writeln!(
        io::stderr().lock(),
        "{context}: {}",
        error.to_string().escape_debug()
    );
    ExitCode::FAILURE
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes_terminal_controls_in_human_and_json_output() {
        let text = "hello\n\x1b[2J\u{009b}31m".to_owned();
        let event = Event::OutputDelta { text: text.clone() };
        for json in [false, true] {
            let mut stdout = Vec::new();
            let mut stderr = Vec::new();
            render(std::slice::from_ref(&event), json, &mut stdout, &mut stderr).unwrap();
            let line = String::from_utf8(stdout).unwrap();
            assert!(
                line.trim_end_matches('\n')
                    .chars()
                    .all(|ch| !ch.is_control())
            );
            assert!(stderr.is_empty());
            if json {
                let value: serde_json::Value = serde_json::from_str(&line).unwrap();
                assert_eq!(value["payload"]["text"], text);
            }
        }
    }
}
