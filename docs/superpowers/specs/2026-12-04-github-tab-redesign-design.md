# GitHub tab redesign: overview and repository pages

Date: 2026-12-04. Status: agreed with the user, not built. Builds on the Rust companion's GitHub
feed (M1 stage D7) and comes after stage D.

## Why

The current tab shows a contribution graph, a year total and streak, three counts (PRs opened by
you, reviews requested, issues assigned) and CI for up to four repositories. For how this user
works, most of it changes nothing in their day: work arrives as pull requests from agents, issues
move through triage labels (`needs-triage`, `ready-for-agent`, `ready-for-human`, `needs-info`),
CI minutes are billed, and firmware releases come from one repository. The tab should answer
"what needs me, and is anything broken?" at a glance, and let the user drill into one repository.

## What the user sees

Mockups were shown and agreed in the conversation of 2026-12-04 (scratch files, not kept).

### Overview (the GitHub tab's main page)

- Header: back, "GitHub", the user's login.
- A strip of four totals across the listed repositories: **PRs that need you**, **CI failing**,
  **issues for you** (ready-for-human plus assigned), and **CI minutes** (see "Minutes" below).
- Up to 6 tiles, one per listed repository, in the user's order: name, CI dot and state with age
  ("CI running · 4 min"), open PRs needing the user, open issues. A tile is a touch target that
  opens the repository page.
- The contributions tile (year total and streak) is optional and takes one tile when on.

### Repository page (after tapping a tile): the work-queue layout

- Header: back (to the overview), the repository name.
- **Needs you** (top left): up to 3 pull requests waiting on the user in this repository: title,
  `#number`, CI dot, age, and a review chip (Approved, Changes, Review, Draft). Tapping one opens
  it in the PC's browser.
- **CI** (top right): `main` and the most recent other branch run, each Passing / Running /
  Failing; below them the minutes meter(s).
- **Issue queue** (bottom left): counts by the triage labels above. A repository without those
  labels shows "open" and "assigned to you" instead.
- **Bottom right:** on the repository that publishes firmware (`[github] firmware_repo`, default
  the `[updates] repo`), board firmware against the latest release with an "Update available"
  chip. On other repositories, the latest release and the last commit on `main`.

### Minutes

Two meters when available, each "used / included this month":

- **GitHub Actions** minutes for the account that owns the repositories.
- **Blacksmith** minutes (this project's CI runs on Blacksmith runners).

Each is shown only if the companion can read it. Unknown is "—" with the stale style, never 0
(AGENTS.md). If neither is readable the meter row is hidden.

**To verify before building (not yet checked):** which GitHub billing endpoint gives Actions
minutes for this owner (user or organisation) and which token permission it needs; and whether
Blacksmith offers an API for usage and how it authenticates. If Blacksmith has no API, its meter
stays hidden and this spec is updated; it is not scraped from a web page.

## Settings

In `config.toml` now, edited by the tray app's settings window in stage E:

```toml
[github]
repos = ["Georgeos-Development-Good-Morning/Bureau", "owner/website"]   # order = tile order, at most 6
show_contributions = true          # takes one tile
firmware_repo = ""                 # empty = [updates] repo
```

A Blacksmith key, if one is needed, is a new secret in Credential Manager (`blacksmith-key`),
listed in the SECRETS table and `doctor`, never logged.

## Protocol

New optional fields on the `github` message, so an older board keeps showing today's tab and an
older companion leaves the new screens empty:

- `repos`: up to 6 entries `{ id, name, ci: {main, branch, branch_name, age_s}, prs_need_you,
  issues_for_you, prs: [up to 3 {id, number, title, ci, review, age_s}], labels: {...},
  release, last_commit_age_s, firmware: {board, latest} }`.
- `minutes`: `{ github: {used, included}, blacksmith: {used, included} }`, each optional.

Taps reuse `action`: the board names only a repository `id` or a pull request `id` the companion
sent; the companion looks it up in its own state and opens that PR's URL in the browser (the same
path as a `url` shortcut). The board never sends a URL. Field limits (byte lengths, counts) are
set in PROTOCOL.md with the parser, as for every message (`hub_parse_*`, clamped, `hub_utf8_copy`).

## Companion

- Polls each listed repository about every 5 minutes with ETag caching; the GitHub token goes
  only to `api.github.com` (existing rules). Minutes are polled less often (about hourly).
- Builds the totals and per-repository data; a repository it can't read shows as unknown, not
  empty.
- Message size stays under the board's limit: titles cut to the board's byte limits.

## Firmware

- Two screens on the GitHub tab (overview, repository), built from `ui_theme`/`ui_comp` tokens,
  body text ≥ 18 px, captions ≥ 15 px, touch targets ≥ 48 px.
- Unknown values use the stale style. A wake-up touch does not open a repository or a PR.
- Rendered in the simulator with minimal capabilities, offline, empty, one repository, six
  repositories with long names, and extreme counts before it counts as done.

## Out of scope

Merging or approving pull requests from the board; notifications; per-repository settings on the
board; scraping any web page for numbers.
