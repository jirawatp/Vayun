# Covered-window receipt fixture

The optional `covered` Cargo feature adds the passive Windows binary
`vayun-covered`. It is outside the app, its installer and the standard
foreground test. Neither a normal build nor a test runs the witness.
It has no MCP client, approval mechanism, screenshot, key logging,
network calls or driver. It never injects an event.

## Offline checks

Use the same constrained Windows test job as the other Rust suites,
from the repository root. Separate invocations to avoid repeated launches.

```text
cargo clippy --offline --locked --manifest-path qa/foreground-target/Cargo.toml --bin vayun-covered --features covered -- -D warnings
cargo test --offline --locked --manifest-path qa/foreground-target/Cargo.toml --bin vayun-covered --features covered -- --test-threads=1
```

Only the message state machine runs in unit tests. Passing them does
not verify Win32 routing, focus behavior, a capture or MCP dispatch.

## Manual acceptance contract

Real input requires a separately authorized plan. Never run the
foreground input script at the same time. A harness can use the
foreground fixture's existing start signal and fresh random suffix to
display its own inert cover. While that cover is active, the witness
takes `--witness` followed by the foreground fixture PID, its decimal
HWND and the matching twelve-character hexadecimal suffix. Consume
standard output with a pipe. The witness opens a nonactivating 320 by
120 test popup inside the foreground fixture's 380 by 160 client area.

The only output is a JSON line on readiness, each accepted button event
and a rejected sequence. It contains the event type, receiver PID, its
HWND and two counters. Only use the receiver PID for the isolated
`VAYUN_FOREGROUND_PID` restriction in the test build. Do not attach a test
to the installed app or use a person's real model profile.

| Gesture | Window coordinates | Total messages | Completed count |
|---|---|---:|---:|
| Left click | 60, 60 | 2 | 1 |
| Right click | 160, 60 | 4 | 2 |
| Double left click | 260, 60 | 8 | 3 |

Each 48-pixel square changes to gray after a complete gesture. The receiver
requires messages within 16 pixels per axis of the specified center and
accepts the Windows double-click message or two pairs within the system
double-click interval. The client must never substitute two separate
commands for the double click. Require independent approval and an
exactly scoped read around every gesture. Stop at any uncertainty,
including an unverified dispatch, and never retry an input.

The witness rechecks the cover, geometry and physical cursor on button
messages and a 100 ms timer. It also stops on focus gain and expires after
180 seconds. A poll cannot exclude a change between samples. A message
count alone cannot prove its source. Compare against the actual MCP
result, before and after images and driver evidence in an isolated
Windows test environment.
