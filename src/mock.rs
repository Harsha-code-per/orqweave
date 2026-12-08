use std::{
    env, fmt, io,
    io::{Read, Write},
    process::ExitStatus,
    thread,
    time::Duration,
};

use clap::ValueEnum;
use tokio::process::Command;

use crate::{
    events::Event,
    runtime::{self, Limits, RunError},
};

const STREAM_LIMIT: usize = 128 * 1024;
const FRAME_LIMIT: usize = 4096;
const FAILURE_STATUS: u8 = 1;

#[derive(Clone, Copy, ValueEnum)]
#[value(rename_all = "kebab-case")]
pub enum Scenario {
    Success,
    Failure,
    Malformed,
    Slow,
    OversizedStdout,
    OversizedStderr,
}

#[derive(Debug)]
pub enum MockError {
    CurrentExecutable(io::Error),
    Process(RunError),
    Protocol(String),
    ExitMismatch { status: ExitStatus, stderr: String },
}

impl MockError {
    pub fn is_cancelled(&self) -> bool {
        matches!(self, Self::Process(error) if error.is_cancelled())
    }
}

impl fmt::Display for MockError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CurrentExecutable(error) => {
                write!(f, "could not locate the mock fixture executable: {error}")
            }
            Self::Process(error) => error.fmt(f),
            Self::Protocol(error) => write!(f, "mock protocol error: {error}"),
            Self::ExitMismatch { status, stderr } => {
                write!(f, "mock fixture terminal event disagrees with {status}")?;
                if !stderr.is_empty() {
                    write!(f, "; fixture stderr prefix: {stderr}")?;
                }
                Ok(())
            }
        }
    }
}

pub async fn run(scenario: Scenario, timeout: Duration) -> Result<Vec<Event>, MockError> {
    let executable = env::current_exe().map_err(MockError::CurrentExecutable)?;
    let scenario = scenario
        .to_possible_value()
        .expect("scenario has a CLI name");
    let mut command = Command::new(executable);
    command
        .env_clear()
        .args(["mock-fixture", scenario.get_name()]);

    let capture = runtime::run(
        &mut command,
        Limits {
            timeout,
            stdout_bytes: STREAM_LIMIT,
            stderr_bytes: STREAM_LIMIT,
        },
        tokio::signal::ctrl_c(),
    )
    .await
    .map_err(MockError::Process)?;

    let events = parse_events(&capture.stdout).map_err(MockError::Protocol)?;
    if capture.status.success() != matches!(events.last(), Some(Event::Completed)) {
        let prefix = &capture.stderr[..capture.stderr.len().min(256)];
        return Err(MockError::ExitMismatch {
            status: capture.status,
            stderr: String::from_utf8_lossy(prefix).into_owned(),
        });
    }
    Ok(events)
}

fn parse_events(stdout: &[u8]) -> Result<Vec<Event>, String> {
    let mut events = Vec::new();
    for (index, line) in stdout.split_inclusive(|byte| *byte == b'\n').enumerate() {
        let number = index + 1;
        if line.len() > FRAME_LIMIT {
            return Err(format!(
                "line {number} exceeds the {FRAME_LIMIT}-byte frame limit"
            ));
        }
        if events.last().is_some_and(Event::is_terminal) {
            return Err(format!("line {number} follows a terminal event"));
        }
        let event = serde_json::from_slice(line).map_err(|error| {
            format!(
                "line {number}, column {} has invalid JSON or event fields",
                error.column()
            )
        })?;
        if matches!(event, Event::Started) != events.is_empty() {
            return Err(format!(
                "line {number} violates the single initial started event rule"
            ));
        }
        events.push(event);
    }
    if !events.last().is_some_and(Event::is_terminal) {
        return Err("missing terminal event".into());
    }
    Ok(events)
}

pub fn fixture(scenario: Scenario) -> io::Result<u8> {
    let (bytes, status): (&[u8], _) = match scenario {
        Scenario::Success => (include_bytes!("../tests/fixtures/success.jsonl"), 0),
        Scenario::Failure => (
            include_bytes!("../tests/fixtures/failure.jsonl"),
            FAILURE_STATUS,
        ),
        Scenario::Malformed => (include_bytes!("../tests/fixtures/malformed.jsonl"), 0),
        Scenario::Slow => {
            thread::sleep(Duration::from_secs(20));
            (include_bytes!("../tests/fixtures/success.jsonl"), 0)
        }
        Scenario::OversizedStdout => {
            flood(&mut io::stdout().lock())?;
            return Ok(0);
        }
        Scenario::OversizedStderr => {
            flood(&mut io::stderr().lock())?;
            return Ok(0);
        }
    };
    let mut stdout = io::stdout().lock();
    stdout.write_all(bytes)?;
    stdout.flush()?;
    Ok(status)
}

fn flood(output: &mut impl Write) -> io::Result<()> {
    io::copy(
        &mut io::repeat(b'x').take((STREAM_LIMIT + 1) as u64),
        output,
    )?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn accepts_crlf_unterminated_final_line_and_unknown_fields() {
        let json = b"{\"kind\":\"started\",\"extra\":true}\r\n{\"kind\":\"completed\"}";
        assert_eq!(
            parse_events(json).unwrap(),
            [Event::Started, Event::Completed]
        );
    }

    #[test]
    fn rejects_bad_fields_invalid_utf8_and_oversized_frames() {
        for input in [
            &b"{\"kind\":\"not_supported\"}"[..],
            &b"{\"kind\":\"output_delta\",\"payload\":{}}"[..],
            &b"{\"kind\":\"\xff\"}"[..],
        ] {
            assert!(
                parse_events(input)
                    .unwrap_err()
                    .contains("invalid JSON or event fields")
            );
        }
        assert!(
            parse_events(&vec![b' '; FRAME_LIMIT + 1])
                .unwrap_err()
                .contains("frame limit")
        );
    }

    #[test]
    fn rejects_invalid_lifecycle() {
        assert!(
            parse_events(b"{\"kind\":\"completed\"}")
                .unwrap_err()
                .contains("initial started event")
        );
        assert!(
            parse_events(b"{\"kind\":\"started\"}\n{\"kind\":\"started\"}")
                .unwrap_err()
                .contains("initial started event")
        );
        assert!(
            parse_events(b"{\"kind\":\"started\"}")
                .unwrap_err()
                .contains("missing terminal")
        );
        assert!(
            parse_events(
                b"{\"kind\":\"started\"}\n{\"kind\":\"completed\"}\n{\"kind\":\"completed\"}"
            )
            .unwrap_err()
            .contains("follows a terminal event")
        );
    }
}
