# GitHub tab redesign: implementation plan

Spec: `docs/superpowers/specs/2026-12-04-github-tab-redesign-design.md`. Order follows AGENTS.md
"a new message" (protocol, fixtures, parser, model, page, companion, mock board).

## Decisions taken while planning

- Fields are additive on `github`: `repos` (up to 6) and `minutes`. An old board ignores them; with
  no `repos` the new board keeps drawing today's page (the "legacy view"), so an old companion
  or an empty `[github] repos` changes nothing.
- The board names things back with `action` kind `github`, id `pr:<pr id>` (`<repo id>:<number>`,
  at most 15 bytes). The companion keeps the last `github` payload's id -> URL table in its own
  state and opens the URL itself; an id it does not know gets `unknown id`. A repository tile is
  only navigation on the board (nothing is sent).
- Per repository the companion asks one GraphQL query (PRs needing the user, review decision,
  CI rollup, label counts, release, last commit) and one REST `actions/runs?per_page=10` (ETag).
  GraphQL replaces dozens of search calls, which GitHub limits to 30 a minute.
- Minutes: only the GitHub Actions meter (see the spec's "Verified" notes): usage endpoint, hourly,
  classic-token only, included minutes from config. Blacksmith: no API, not built.
- The contributions tile takes a tile slot, so with six repositories it is left out.

## Steps

1. Protocol: `PROTOCOL.md` (`github`, `action` kind `github`), fixtures in `protocol/fixtures/github/`
   (`repos`, `repos-six`, `repos-unknown`, `minutes-unknown`), compatibility with the existing ones.
2. Firmware model and parser: `ui.h` types, `hub_parse_github` additions (clamp, `hub_utf8_copy`,
   `id_copy` for ids), `ui_model.c` (age clock), `hub_parse_action_result` accepts kind `github`;
   host tests in `test_hub.c` (with fuzz) and `test_model.c`, fixtures in `test_fixtures.c`.
3. Firmware UI: `ui_github.c` gets the overview and repository views (legacy view kept),
   a `back` hook in `ui_page_t` so Back on the repository returns to the overview; simulator state
   `BUREAU_GITHUB=` for the renders; sweep minimal caps, offline, empty, 1 and 6 repos, extreme.
4. Companion (`companion-rs/`): `[github]` config (`repos` <= 6, `show_contributions`,
   `firmware_repo`, `actions_included_minutes`, `minutes_owner`), per-repo polling and payload
   builder in `bureau-providers/src/github.rs`, `ActionKind::Github` in `bureau-core/src/actions.rs`
   and its handler in `bureau-cli/src/assemble.rs` using the url-shortcut opener; tests with fake
   replies only.
5. Mock board `CHECKS` accept and validate the new fields; Python tests.
6. Verify: host tests (ASan/UBSan), sim renders inspected, cargo fmt/clippy/test/parity, pytest,
   `idf.py build` + `size` if ESP-IDF is usable.
