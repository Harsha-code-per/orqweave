use std::{
    fmt, io,
    process::{ExitStatus, Stdio},
    time::Duration,
};

use tokio::{
    io::{AsyncRead, AsyncReadExt},
    process::{Child, Command},
    time::{Instant, sleep_until, timeout},
};

const CLEANUP_TIMEOUT: Duration = Duration::from_secs(2);

#[derive(Clone, Copy)]
pub struct Limits {
    pub timeout: Duration,
    pub stdout_bytes: usize,
    pub stderr_bytes: usize,
}

#[derive(Debug)]
pub struct Captured {
    pub status: ExitStatus,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

#[derive(Clone, Copy, Debug)]
pub enum Stream {
    Stdout,
    Stderr,
}

impl fmt::Display for Stream {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Stdout => "stdout",
            Self::Stderr => "stderr",
        })
    }
}

#[derive(Debug)]
pub enum RunError {
    Io {
        operation: &'static str,
        source: io::Error,
    },
    Read {
        stream: Stream,
        source: io::Error,
    },
    TimedOut(Duration),
    Cancelled,
    OutputLimit {
        stream: Stream,
        limit: usize,
    },
    Cleanup {
        reason: Box<Self>,
        source: io::Error,
    },
}

impl RunError {
    pub fn is_cancelled(&self) -> bool {
        match self {
            Self::Cancelled => true,
            Self::Cleanup { reason, .. } => reason.is_cancelled(),
            _ => false,
        }
    }
}

impl fmt::Display for RunError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { operation, source } => write!(f, "could not {operation}: {source}"),
            Self::Read { stream, source } => write!(f, "could not read child {stream}: {source}"),
            Self::TimedOut(limit) => write!(f, "process timed out after {} ms", limit.as_millis()),
            Self::Cancelled => f.write_str("process cancelled"),
            Self::OutputLimit { stream, limit } => {
                write!(f, "process {stream} exceeded the {limit}-byte limit")
            }
            Self::Cleanup { reason, source } => {
                write!(
                    f,
                    "{reason}; direct child cleanup could not be confirmed: {source}"
                )
            }
        }
    }
}

/// Supervises a preconfigured direct child, with one deadline for exit and both pipe drains.
pub async fn run(
    command: &mut Command,
    limits: Limits,
    cancellation: impl Future<Output = io::Result<()>>,
) -> Result<Captured, RunError> {
    let mut child = None;
    let deadline = Instant::now() + limits.timeout;

    let result = tokio::select! {
        // Poll cancellation first so an already-cancelled run never spawns a child.
        biased;
        signal = cancellation => match signal {
            Ok(()) => Err(RunError::Cancelled),
            Err(source) => Err(RunError::Io { operation: "listen for cancellation", source }),
        },
        () = sleep_until(deadline) => Err(RunError::TimedOut(limits.timeout)),
        outcome = async {
            let child = child.insert(command
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .kill_on_drop(true)
                .spawn()
                .map_err(|source| RunError::Io { operation: "spawn child", source })?);
            collect(child, limits).await
        } => outcome,
    };

    // The join future and its pipe handles have dropped, freeing the child for cleanup.
    match (result, child) {
        (Err(reason), Some(mut child)) => match stop(&mut child).await {
            Ok(()) => Err(reason),
            Err(source) => Err(RunError::Cleanup {
                reason: Box::new(reason),
                source,
            }),
        },
        (result, _) => result,
    }
}

async fn collect(child: &mut Child, limits: Limits) -> Result<Captured, RunError> {
    let stdout = child.stdout.take().expect("stdout configured as piped");
    let stderr = child.stderr.take().expect("stderr configured as piped");
    let (stdout, stderr, status) = tokio::try_join!(
        capture(stdout, limits.stdout_bytes, Stream::Stdout),
        capture(stderr, limits.stderr_bytes, Stream::Stderr),
        async {
            child.wait().await.map_err(|source| RunError::Io {
                operation: "wait for child",
                source,
            })
        },
    )?;
    Ok(Captured {
        status,
        stdout,
        stderr,
    })
}

async fn capture(
    mut pipe: impl AsyncRead + Unpin,
    limit: usize,
    stream: Stream,
) -> Result<Vec<u8>, RunError> {
    let mut bytes = Vec::with_capacity(limit);
    let mut buffer = [0; 8192];
    loop {
        let count = pipe
            .read(&mut buffer)
            .await
            .map_err(|source| RunError::Read { stream, source })?;
        if count == 0 {
            return Ok(bytes);
        }
        if count > limit - bytes.len() {
            return Err(RunError::OutputLimit { stream, limit });
        }
        bytes.extend_from_slice(&buffer[..count]);
    }
}

async fn stop(child: &mut Child) -> io::Result<()> {
    match timeout(CLEANUP_TIMEOUT, child.kill()).await {
        Ok(Err(error)) if child.try_wait()?.is_none() => Err(error),
        Ok(_) => Ok(()),
        Err(_) => Err(io::Error::new(
            io::ErrorKind::TimedOut,
            "timed out waiting for child to exit",
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write;

    const FIXTURE_MARKER: &str = "ORQWEAVE_RUNNER_TEST_CHILD";
    const PIPE_BYTES: usize = 128 * 1024;
    const TEST_LIMITS: Limits = Limits {
        timeout: Duration::from_secs(5),
        stdout_bytes: PIPE_BYTES + 4096,
        stderr_bytes: PIPE_BYTES + 4096,
    };

    #[test]
    fn runner_fixture() {
        match std::env::var(FIXTURE_MARKER).as_deref() {
            Ok("slow") => std::thread::sleep(Duration::from_secs(20)),
            Ok("pipes") => {
                io::stderr()
                    .lock()
                    .write_all(&vec![b'E'; PIPE_BYTES])
                    .unwrap();
                io::stdout()
                    .lock()
                    .write_all(&vec![b'O'; PIPE_BYTES])
                    .unwrap();
            }
            _ => {}
        }
    }

    fn fixture_command(mode: &str) -> Command {
        let mut command = Command::new(std::env::current_exe().unwrap());
        command.env_clear().env(FIXTURE_MARKER, mode).args([
            "--exact",
            "runtime::tests::runner_fixture",
            "--nocapture",
        ]);
        command
    }

    #[tokio::test]
    async fn drains_both_pipes_under_backpressure() {
        let captured = run(
            &mut fixture_command("pipes"),
            TEST_LIMITS,
            std::future::pending(),
        )
        .await
        .unwrap();
        assert!(captured.status.success());
        assert_eq!(captured.stderr, vec![b'E'; PIPE_BYTES]);
        assert_eq!(
            captured.stdout.iter().filter(|&&byte| byte == b'O').count(),
            PIPE_BYTES
        );
    }

    #[tokio::test]
    async fn cancels_and_reaps_a_running_child() {
        let result = run(&mut fixture_command("slow"), TEST_LIMITS, async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            Ok(())
        })
        .await;
        assert!(matches!(result, Err(RunError::Cancelled)), "{result:?}");
    }

    #[tokio::test]
    async fn already_cancelled_skips_spawn() {
        let mut command = Command::new("orqweave-nonexistent-test-binary");
        let limits = Limits {
            timeout: Duration::from_secs(1),
            stdout_bytes: 0,
            stderr_bytes: 0,
        };
        let result = run(&mut command, limits, std::future::ready(Ok(()))).await;
        assert!(matches!(result, Err(RunError::Cancelled)), "{result:?}");
    }

    #[tokio::test]
    async fn capture_accepts_exact_limit_and_fails_on_first_extra_byte() {
        assert_eq!(
            capture(&b"abc"[..], 3, Stream::Stdout).await.unwrap(),
            b"abc"
        );
        assert!(matches!(
            capture(&b"abcd"[..], 3, Stream::Stderr).await,
            Err(RunError::OutputLimit {
                stream: Stream::Stderr,
                limit: 3
            })
        ));
    }
}
