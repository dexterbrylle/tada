<img src="assets/tada-icon.svg" width="80" alt="Tada icon">

# Tada

A small menu bar app that shows how much quota your AI coding tools have left.

<img src="docs/menu.png" width="336" alt="The Tada menu: a gauge for each tool, then every limit with its reset time">

The menu bar shows one mark per tool, and answers one question: can I use this one now? A plan is a
bar that empties as you use it. A prepaid balance is a dot, which turns into a ring below $1. With
five or more tools you get up to three bars and one mark that sums up the rest.

Click for a gauge per tool. Click a gauge, or "Show details", for every limit and when it resets.
Numbers turn red at 14% left. A limit that is used up says so in grey, since there is nothing to do
but wait.

It does one thing and stays small: a 0.6 MB native binary written in Rust, with no web view, no
settings window and no account.

| Tool | Shows | Read from |
| --- | --- | --- |
| Claude | 5-hour and weekly limits | `claude` |
| Codex | 5-hour and weekly limits | `codex` |
| Antigravity | 5-hour and weekly limits, per model group | `agy` |
| DeepSeek | prepaid balance | API key saved in [Pi](https://pi.dev) |
| Moonshot | prepaid balance | API key saved in Pi |

Tada finds the tools you have by itself. There is nothing to set up.

## It never touches your logins

Tada does not read, store or send the tokens of Claude, Codex or Antigravity, and never calls their
servers. It runs the command line program you already have and reads what it prints, so the program
does its own signing in. None of these reads uses model tokens. If a Claude read ever reports a cost,
Tada stops reading Claude until you restart it.

It reads one other value itself: the time of Claude's last real update, from `~/.claude.json`, so it can
tell a repeated old number from a current one.

DeepSeek and Moonshot have no such program, so for those two Tada uses the API key that Pi keeps in
`~/.pi/agent/auth.json`. Each key goes only to its own vendor, `api.deepseek.com` or
`api.moonshot.ai`, over HTTPS with redirects off. It is handed to `curl` on stdin, so it never shows
in the process list. Other logins in that file are skipped. A key that Pi gets by running a command
is not supported, and the menu says so.

Tada sends nothing to anyone else. It has no analytics.

## Install

There is no download yet, so build it. You need an Apple silicon Mac with macOS 14 or later, the
Xcode command line tools and [Rust](https://rustup.rs).

```sh
git clone https://github.com/dexterbrylle/tada.git
cd tada
make install
```

This puts `Tada.app` in `/Applications`. Open it, and turn on **Open at login** in its menu if you
want it there every day. To update, pull and run `make install` again.

To install somewhere else, put `TADA_INSTALL_DIR=/some/folder` in a file called `local.env`, which
git ignores.

To uninstall, turn off Open at login, quit Tada and move it to the Trash. It keeps one small folder,
`~/Library/Application Support/Tada`.

## Staying out of the way

- It refreshes every 15 minutes, when you open the menu if the numbers are over a minute old, and
  after the Mac wakes. ⌘R refreshes right away.
- It reads one tool at a time, and stops any read that hangs.
- When a read fails, the last good numbers stay, dimmed, with the reason. Numbers over an hour old
  turn grey.
- It never guesses: output it does not recognise is a failed read, not a wrong number.
- Idle, it uses no CPU and less than 20 MB of memory.

## Diagnostics

```sh
/Applications/Tada.app/Contents/MacOS/tada --print
```

This reads everything once and prints it as text. The exit code is 0 if at least one tool was read.

## Development

```sh
make             # build dist/Tada.app
make test        # tests and clippy
make screenshot  # redraw docs/menu.png
make icon        # rebuild assets/Tada.icns from the SVG
```

| Path | What it is |
| --- | --- |
| `src/model.rs` | The shared types, and the rules for low, stale and used up |
| `src/vendors/` | The command and the parser for each tool. `balance.rs` is the one `curl` call that the API-key vendors share |
| `src/detect.rs` | Finds the installed tools |
| `src/probe.rs` | Runs one child process with a timeout, an output cap and its own process group |
| `src/refresh.rs` | When to refresh, and how results update the rows |
| `src/icon.rs`, `src/menu.rs`, `src/palette.rs` | Draws the icon and the menu |
| `src/app.rs` | The status item, the timers and the menu actions |
| `src/timefmt.rs`, `src/print.rs` | Dates and times, and `--print` |
| `tests/fixtures/` | Real output from each tool, with personal details removed |

To add a tool, start from its real output: save a cleaned copy in `tests/fixtures/`, then write the
parser against it. A tool is only added when reading it costs nothing and needs no login token.
OpenCode, OMP and Kimi already have a colour and a place in the menu, but no one has captured a
working reply from them yet.

## License

[MIT](LICENSE)

Tada is not affiliated with Anthropic, OpenAI, Google, DeepSeek or Moonshot AI. Their names belong to
them.
