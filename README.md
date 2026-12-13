# Tada

A macOS menu bar app, written in Rust, that shows how much quota is left for each AI coding
tool installed on this Mac: one small bar per tool, in the order Claude, Codex, Antigravity,
DeepSeek.

It runs the tools' own command line programs and reads their output. It never reads, stores
or sends their tokens, and it never calls their servers itself. The one secret it handles is
the DeepSeek key from `~/.pi/agent/auth.json`, which goes only to `api.deepseek.com`.

## Build

```sh
sh scripts/build-app.sh
```

That builds the release binary and leaves `dist/Tada.app`, ad-hoc signed, with `assets/Tada.icns`
as its icon. The script finds
`cargo` on `PATH` or in `/Volumes/Codex/rust/cargo/bin`, and sets `MACOSX_DEPLOYMENT_TARGET`
to 14.0. Apple silicon, macOS 14 or later.

## Install

```sh
sh scripts/build-app.sh --install
```

That quits a running copy and copies the bundle to `/Volumes/Codex/Applications`.

## `--print`

```sh
./target/release/tada --print
```

One refresh, printed as plain text: every vendor, window, percentage or balance, the reset
time, and any error. Exit code 0 if at least one vendor was read, 1 otherwise. It is the
quickest way to compare the app against each tool's own usage screen.

## Credentials

The app never touches the `Claude Code-credentials` Keychain item, the tokens in
`~/.codex/auth.json`, or any Antigravity token. It runs your own unmodified CLI, which still
does its own authentication. A key stored by a command (a value starting with `!`) is not
run; DeepSeek then shows "Key is stored by a command, not supported".

It also reads only the saved fetch time (`cachedUsageUtilization.fetchedAtMs`) from
`~/.claude.json`, to tell a repeated old Claude reading from a current one.

## Project layout

| Path | Job |
|---|---|
| `src/model.rs` | the shared types, and the small rules (low, stale, rounding) |
| `src/timefmt.rs` | date and time parsing and formatting, in the local zone |
| `src/probe.rs` | run one child process with a timeout, an output cap and its own process group |
| `src/detect.rs` | find installed vendors |
| `src/refresh.rs` | the refresh triggers, the detection cache, and the row updates |
| `src/vendors/` | the command and the parser for each vendor |
| `src/icon.rs`, `src/menu.rs`, `src/app.rs` | the status item, the icon and the menu |
| `src/print.rs` | `--print` |
| `scripts/build-app.sh` | build, sign and install the bundle |
| `scripts/make-icon.sh` | rebuild `assets/Tada.icns` from `assets/tada-icon.svg` |

Unit tests live beside the code: `cargo test --offline --lib`.
