# Orqweave

Orqweave is an early-stage local-first Rust runtime for AI coding workflows. The M0 foundation runs deterministic mock fixtures locally with bounded output, deadlines, and cancellation. It makes no provider calls and needs no AI account.

## Run from source

Use the stable Rust toolchain and Cargo.

```sh
cargo run -- --help
cargo run -- --version
cargo run -- doctor
cargo run -- mock-run success
cargo run -- mock-run failure
cargo run -- mock-run success --json
cargo run -- mock-run slow --timeout-ms 100
```

`doctor` checks the local executable and reports the platform and mock execution mode. `mock-run success` prints progress and exits `0`. `mock-run failure` prints the intentional failure to stderr and exits `1`. A deadline, malformed protocol, or excess output also exits `1`. Invalid CLI input exits `2`. Pressing Ctrl-C during an active mock run requests cancellation and exits `4`.

`--json` emits one event per line to stdout with `schema_version`, `sequence`, `kind`, and a `payload` when applicable. Diagnostics go to stderr. Events are emitted after capture and validation. Each child stream is capped at 128 KiB, each stdout record at 4 KiB, and the default deadline is five seconds. The first byte over a stream limit ends the run.

## Process supervision

The runner terminates and waits for the direct child on timeout or cancellation. Unix process groups and Windows Job Objects are outside M0. Descendants can survive and keep inherited pipes open. On Windows, pending Tokio pipe reads can outlive the supervision deadline, so the command bounds its runtime shutdown wait separately. Cleanup failures are reported. This tool is for the bundled fixtures at this stage.

## License

Apache-2.0. See [LICENSE](LICENSE).
