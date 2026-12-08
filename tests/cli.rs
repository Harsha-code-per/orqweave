use std::{
    process::{Command, Output},
    time::{Duration, Instant},
};

fn cli(args: &[&str]) -> Output {
    Command::new(env!("CARGO_BIN_EXE_orqweave"))
        .args(args)
        .output()
        .expect("CLI launches")
}

fn stdout(output: &Output) -> &str {
    std::str::from_utf8(&output.stdout).unwrap()
}

fn stderr(output: &Output) -> &str {
    std::str::from_utf8(&output.stderr).unwrap()
}

#[test]
fn help_version_and_doctor_describe_the_local_foundation() {
    let help = cli(&["--help"]);
    assert!(help.status.success());
    assert!(stdout(&help).contains("mock-run"));
    assert!(!stdout(&help).contains("mock-fixture"));

    let version = cli(&["--version"]);
    assert!(version.status.success());
    assert_eq!(
        stdout(&version).trim(),
        concat!("orqweave ", env!("CARGO_PKG_VERSION"))
    );

    let doctor = cli(&["doctor"]);
    assert!(doctor.status.success());
    assert!(stdout(&doctor).contains("Executable: available"));
    assert!(stdout(&doctor).contains("local mock fixtures only"));
}

#[test]
fn mock_success_emits_ordered_jsonl() {
    let output = cli(&["mock-run", "success", "--json"]);
    assert!(output.status.success(), "{}", stderr(&output));
    assert!(output.stderr.is_empty());
    let events: Vec<serde_json::Value> = stdout(&output)
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(events.len(), 3);
    for (index, event) in events.iter().enumerate() {
        assert_eq!(event["schema_version"], 1);
        assert_eq!(event["sequence"], index + 1);
    }
    assert_eq!(events[0]["kind"], "started");
    assert_eq!(events[1]["kind"], "output_delta");
    assert_eq!(events[1]["payload"]["text"], "Local mock work finished.");
    assert_eq!(events[2]["kind"], "completed");
}

#[test]
fn mock_failure_has_a_nonzero_exit_and_separate_diagnostics() {
    let output = cli(&["mock-run", "failure"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stdout(&output).contains("Local mock work started."));
    assert!(!stdout(&output).contains("completed"));
    assert!(stderr(&output).contains("Intentional mock failure."));
}

#[test]
fn malformed_output_fails_closed_even_when_the_fixture_exits_successfully() {
    let output = cli(&["mock-run", "malformed", "--json"]);
    assert_eq!(output.status.code(), Some(1));
    let event: serde_json::Value = serde_json::from_str(stdout(&output)).unwrap();
    assert_eq!(event["kind"], "failed");
    assert_eq!(event["sequence"], 1);
    assert!(stderr(&output).contains("mock protocol error: line 2"));
}

#[test]
fn deadline_stops_the_slow_fixture_and_rejects_invalid_input() {
    let start = Instant::now();
    let output = cli(&["mock-run", "slow", "--timeout-ms", "100"]);
    assert_eq!(output.status.code(), Some(1));
    assert!(stderr(&output).contains("timed out after 100 ms"));
    assert!(!stderr(&output).contains("cleanup could not be confirmed"));
    assert!(start.elapsed() < Duration::from_secs(10));

    let invalid = cli(&["mock-run", "slow", "--timeout-ms", "0"]);
    assert_eq!(invalid.status.code(), Some(2));
}

#[test]
fn stdout_and_stderr_limits_fail_independently() {
    for (scenario, stream) in [
        ("oversized-stdout", "stdout"),
        ("oversized-stderr", "stderr"),
    ] {
        let output = cli(&["mock-run", scenario]);
        assert_eq!(output.status.code(), Some(1));
        assert!(output.stdout.is_empty());
        assert!(stderr(&output).contains(&format!("{stream} exceeded the 131072-byte limit")));
        assert!(!stderr(&output).contains("cleanup could not be confirmed"));
    }
}
