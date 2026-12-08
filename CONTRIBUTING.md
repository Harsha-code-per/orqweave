# Contributing

Keep pull requests small, include tests for failures and invariants, and document any platform limitations. Open an issue before proposing an architecture change. Keep private prompts, credentials, and proprietary source out of contributions. Use bundled fixtures in automated tests.

```sh
cargo fmt --all -- --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test --all-features
```
