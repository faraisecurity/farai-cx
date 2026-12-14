# farai-cx — the Farai client

`farai` is the command-line client for the Farai platform: it talks to the
hosted control plane, runs agent sessions, and can connect your own machine
as an execution environment of a cloud session.

## Build

Requires Rust 1.100 (pinned in `rust-toolchain.toml`).

```sh
cd farai-rs
cargo build --release -p farai-cli
```

The binary is `target/release/farai`.

## Use

```sh
farai login                 # device-flow sign-in to the Farai platform
farai projects list         # inspect your projects
farai exec "fix the tests"  # run an agent turn in a cloud session
farai connect --session <id>  # attach this machine as a connector environment
```

`farai exec` and the interactive TUI default to cloud sessions when logged in;
pass `--remote ws://host:port` to talk to a specific app-server instead.

## License

See LICENSE.
