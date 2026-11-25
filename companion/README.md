# Bureau companion

The Python app that feeds the Bureau board: PC stats, now playing, shortcuts
and the integrations (STM, GitHub, lights, calendars, site checks, Claude Code).
Setup, configuration and screenshots are in the [repo README](../README.md).

```bash
uv sync --extra keys --extra art     # add windows-media / nvidia on Windows, transit for STM buses
uv run bureau init                   # example config.toml
uv run bureau pair                   # type the code the board shows
uv run bureau                        # or: uv run bureau autostart --enable
uv run bureau doctor                 # what this machine supports (never prints secrets)
uv run bureau board-info             # the board's memory, uptime and Wi-Fi from its last report
uv run pytest -q                     # tests
```

Every command: `uv run bureau --help`. A fake board for testing without
hardware: `uv run bureau-mock-board --help`.

## Secrets: where they live, and the trade-offs

| Secret | Stored in | Override |
|---|---|---|
| Board token | OS keychain (`bureau pair`, or `bureau set-token`) | `BUREAU_TOKEN` |
| STM API key | OS keychain (`bureau set-stm-key`) | `BUREAU_STM_KEY` |
| GitHub token | OS keychain (`bureau set-github-token`) | `BUREAU_GITHUB_TOKEN` |
| Calendar feed URLs | `config.toml` (`[countdowns] urls`) | none |

- **Keychain** (Windows Credential Manager, macOS Keychain, Secret Service on
  Linux) is the default: encrypted at rest and tied to your login. Any program
  running as you can usually still read it; on macOS you may be asked to allow it.
  On a Linux machine without a Secret Service (headless, containers) `keyring`
  has no backend and the companion falls back to the environment variables.
  Do not install `keyrings.alt` to "fix" that: its file backends store secrets in
  plain text or with a hard-coded key.
- **Environment variables** are simplest for services and CI, but they are
  visible to other processes running as the same user (e.g. `/proc/<pid>/environ`)
  and tend to end up in shell history or unit files.
- **Calendar feed URLs** are secret addresses (anyone with one can read the
  calendar) and live in `config.toml`. `bureau init` creates that file readable by
  you only (mode 600 on macOS/Linux), and the companion warns when a config with
  feeds is readable by other users. On Windows it inherits your profile's ACLs.

What the companion does to keep them out of sight:

- Logs and `bureau doctor` never print a secret: doctor shows "set (N chars)" and
  where it came from, calendar feeds as scheme and host only. A log filter also
  replaces any known secret value that a library might print, and the websockets
  library's frame-level debug log (which would show the token in `hello`) stays off
  even with `-v`.
- HTTPS certificates are always verified (Python's default context).
- The board/companion link is plain `ws://` on your LAN (see PROTOCOL.md): the
  board token travels unencrypted, so keep the board on a network you trust.

## What the board can make the companion do

Only what your config lists. Incoming `action` messages carry an id that is
looked up in the local config (shortcuts, lights) or must be `play_pause`,
`next`, `prev`, or `seek:<seconds>` / `volume:<0-100>` (digits only, and only
when the player reported it can seek or set the volume); nothing from the board
is executed or passed to a shell.
`command` shortcuts run the configured command line split into arguments, with
no shell.
