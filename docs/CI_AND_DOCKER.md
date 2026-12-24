# CI, Docker and blocked networks

Moved out of `AGENTS.md`, which has the everyday build and test commands.

## CI's Linux checks in Docker

Or run CI's Linux checks in Docker, from Git Bash, WSL, Linux or macOS (`docker/dev.Dockerfile`:
Ubuntu 24.04 like CI, the Rust toolchain from `rust-toolchain.toml`; the firmware in CI's pinned
ESP-IDF image). `scripts/docker.sh` with no arguments lists its commands: `host-tests`, `sim
[sweep args]`, `ui`, `companion`, `firmware` (into `firmware/build-docker/`), `firmware-signed`,
`ci` (all of them), `shell`, `run CMD`. It builds in a volume (a Windows mount is ~10x slower) and
copies the outputs back where the native scripts put them (sweep images, `renders.sha256` after
`--bless`, the firmware image).
Flashing, the tray app's Windows tests and device tests stay on the host.

## CI

CI (`.github/workflows/ci.yml`) runs by itself for every pull request and every push to
`main`, testing only the half whose files changed (`protocol/`, `PROTOCOL.md` or the workflow:
both halves; the Windows companion job also checks and tests the tray app, natively with MSVC); a
change to docs alone starts nothing. The signed-update firmware profile is built only for a push
to `main` or by hand with `signed`, not for pull requests. GitHub's runners are free only while the repository is public, so run
the checks in `AGENTS.md` first. To test a branch that has no pull request, start it by hand with the
half that changed:
`gh api -X POST repos/Georgeos-Development-Good-Morning/Bureau/actions/workflows/ci.yml/dispatches -f ref=<branch> -f 'inputs[firmware]=false' -f 'inputs[companion_rs]=true'`
(inputs: `companion_rs` (off unless set), `firmware`, `signed`; `signed` builds that profile on any
branch, but only `main` signs it). `.github/workflows/audit.yml` runs `cargo deny check advisories`
on both Cargo.lock files every Monday (and by hand); each workspace's `deny.toml` checks advisories
only. Dependabot proposes action and cargo version updates against `dev` (security updates go to `main`). Jobs that fail within seconds with no
steps were refused by the account's billing, not by the code: say so, don't retry.

## Networks that block Espressif

On a network that blocks `dl.espressif.com` / the component registry, install
the IDF Python env with `idf_tools.py install-python-env --no-constraints`,
export with `IDF_PYTHON_CHECK_CONSTRAINTS=no`, and point `lvgl/lvgl` and
`espressif/mdns` (and `espressif/cjson`) at local clones with `override_path` in a scratch copy of
`main/idf_component.yml` (do not commit that).
