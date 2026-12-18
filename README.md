<img src="assets/tada-icon.svg" width="80" alt="Tada icon">

# Tada

A small menu bar app that shows how much quota your AI coding tools have left.

[Download for Mac](https://github.com/dexterbrylle/tada/releases/latest) · [Website](https://tada.dexterbrylle.com) · [Support on Ko-fi](https://ko-fi.com/dexterbrylle)

<img src="docs/menubar.png" width="44" alt="The Tada menu bar icon: three emptying bars and a low-balance ring">

<img src="docs/menu.png" width="336" alt="The Tada menu: a gauge for each tool, then every limit with its reset time">

The menu bar shows one mark per tool, and answers one question: can I use this one now? A plan is a
bar that empties as you use it. A prepaid balance is a dot, which turns into a ring below $1. With
five or more tools you get up to three bars and one mark that sums up the rest.

Click for a gauge per tool. Click a gauge, or "Show details", for every limit and when it resets.
Numbers turn red at 14% left. A limit that is used up says so in grey, since there is nothing to do
but wait. A model's own weekly limit, such as Claude's Opus line, is a mark on the Week bar at what
that model has left.

Under the gauges, one line counts your sessions in the last 24 hours on this Mac; hover it for each
tool's count. The `>_` button on a tool's row, or **Open in Terminal**, starts that tool in a new
Terminal window.

It does one thing and stays small: a 0.6 MB native binary written in Rust, with no web view, no
settings window and no account.

| Tool | Shows | Read from |
| --- | --- | --- |
| Claude | 5-hour and weekly limits, sessions and requests in the last 24h | `claude` (Claude Code) |
| Codex | 5-hour and weekly limits, threads in the last 24h | `codex` (Codex CLI) |
| Antigravity | 5-hour and weekly limits, per model group, conversations in the last 24h | `agy` (Antigravity CLI) |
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

The sessions line comes from the same programs. Claude's usage reply already counts the last 24
hours. Tada asks Codex's app server for its thread list, from Codex's own index (`thread/list`), and
runs `agy conversations list`, then counts what was touched in the last 24 hours. It reads only the
times: the titles and previews in those replies are dropped, never stored or sent. A count that
cannot be read is left out, and never affects the limits.

To open a tool in Terminal, Tada writes a small script to
`~/Library/Application Support/Tada/Terminal` and asks macOS to open it. It runs in Terminal, or in
whichever app you set to open `.command` files, from your home folder, with no permission prompt.

DeepSeek and Moonshot have no such program, so for those two Tada uses the API key that Pi keeps in
`~/.pi/agent/auth.json`. Each key goes only to its own vendor, `api.deepseek.com` or
`api.moonshot.ai`, over HTTPS with redirects off. It is handed to `curl` on stdin, so it never shows
in the process list. Other logins in that file are skipped. A key that Pi gets by running a command
is not supported, and the menu says so.

Tada sends nothing to anyone else. It has no analytics.

## Install

You need an Apple silicon Mac with macOS 14 or later.

Download the `.dmg` from [GitHub Releases](https://github.com/dexterbrylle/tada/releases/latest),
open it and drag Tada to Applications. It is signed with a Developer ID and notarized by Apple. To
update, download the new one and replace the app.

Open Tada, and turn on **Open at login** in its menu if you want it there every day.

### Build from source

You need the Xcode command line tools and [Rust](https://rustup.rs).

```sh
git clone https://github.com/dexterbrylle/tada.git
cd tada
make install
```

This puts `Tada.app` in `/Applications`. To update, pull and run `make install` again.

To install somewhere else, run `TADA_INSTALL_DIR=/some/folder make install`, or put
`TADA_INSTALL_DIR=/some/folder` in a git-ignored `local.env` file to keep it across updates.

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

```text
Claude
  5-hour   12% left  1h 20m
  Week     41% left  Sat 19 Dec
Codex
  5-hour   63% left  3h 05m
  Week     8% left  Sun 20 Dec
DeepSeek
  $0.62 left
Last 24h on this Mac: Claude 6 sessions, 65 requests · Codex 25 threads · Antigravity 14 conversations
```

## Development

```sh
make             # build dist/Tada.app
make dmg         # package a signed .dmg, without notarizing
make release     # package, sign and notarize the .dmg
make test        # tests and clippy
make screenshot  # redraw the README screenshots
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
| `src/launch.rs` | Opens a tool in a terminal window |
| `src/timefmt.rs`, `src/print.rs` | Dates and times, and `--print` |
| `tests/fixtures/` | Real output from each tool, with personal details removed |

To add a tool, start from its real output: save a cleaned copy in `tests/fixtures/`, then write the
parser against it. A tool is only added when reading it costs nothing and needs no login token.
OpenCode, OMP and Kimi already have a colour and a place in the menu, but no one has captured a
working reply from them yet. If you use one of them, open an issue or pull request with a cleaned
capture.

`make dmg` and `make release` need a Developer ID. Set `TADA_SIGN_IDENTITY` to yours, and for
`make release` set `TADA_NOTARY_PROFILE` to a `notarytool` keychain profile.

## Support

Tada is free. If it helps you, you can support it on [Ko-fi](https://ko-fi.com/dexterbrylle) or
[Buy Me a Coffee](https://buymeacoffee.com/dexterbrylle).

## License

[MIT](LICENSE)

Tada is not affiliated with Anthropic, OpenAI, Google, DeepSeek or Moonshot AI. Their names belong to
them.
