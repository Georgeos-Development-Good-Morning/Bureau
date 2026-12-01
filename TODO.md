# Plan

What is done and verified is in `docs/ENGINEERING_STATUS.md`; the security findings are in
`docs/SECURITY_REVIEW_2026-11-28.md`. Issues: https://github.com/Georgeos-Development-Good-Morning/Bureau/issues
(labels: `P1`/`P2`/`P3` priority, `effort:S|M|L`, `hardware-test` = needs the board).

Order inside each step: quickest wins first.

## 1. Land what is built (now)

- [x] Commit the `review-2026-11-28` branch and merge it to `main` (done: the branch is already an ancestor of `main`).
- [ ] #3 CI never runs. The workflow is on GitHub's own runners now and starts by itself on
  pull requests and pushes to `main` (or by hand, a tick box per half), but GitHub refuses the jobs: "recent account payments
  have failed or your spending limit needs to be increased". Needs the account's owner
  (Settings > Billing & plans); then start one run and fix what a first real run shows. (S)

## 2. Prove it on the board (P1, mostly waiting time)

- [ ] #17 Board check for the architecture pass: done except memory after some hours. (S)
- [ ] #6 Sleep / Standby / wake on the real panel. (S)
- [ ] #5 OTA rollback with a deliberately crashing image. (S)
- [ ] #4 Overnight stability run (baseline in the issue). (M)

## 3. Security (P1–P2)

- [x] #2 OTA refuses lower-version firmware unless forced. (S) Mechanism built; host test and
  ESP-IDF build pass; run on the board 2026-11-29. Only meaningful with #2b.
- [x] #2b The version's third part follows the commit (`firmware/version.cmake`: hours since
  2026-01-01 UTC), so an older commit is an older version with nothing to bump. ESP-IDF build
  and host test pass; not flashed. The next image on the board reports `0.2.8005` or later;
  older images then need `--force`. (S)
- [ ] #1 Challenge-response sign-in, so the token never travels (protocol change). (L)
      Until then: build with `sdkconfig.signed` if the LAN isn't fully trusted.

## 4. Companion and sleep (P2)

- [ ] #10 `bureau doctor` warns: two companions, weak signal, VPN multicast. (M)
- [ ] #7 `screen` message: no covers and slower stats while the screen is dark. (M)
- [ ] #12 Wi-Fi recovery after a router restart. (S)
- [ ] #11 Touch accuracy and frame times. (M)
- [ ] #16 Agents page: usage from every AI tool (omp providers, Codex, ...), not only Claude. (M)

## 5. Later (P3)

- [ ] #14 Morning window choice, persistent DND override, page eviction. (S)
- [ ] #9 Wi-Fi power save while dark, measured. (S)
- [ ] #8 Lower panel pixel clock while dark, bench-tested. (M)
- [ ] #13 Hidden SSIDs, AZERTY keyboard. (M)
- [ ] #15 Encrypted transport. (L)

## Home network chores (no code)

- [ ] Give the Govee lights fixed `ip = "..."` entries in `config.toml`, and reserve their
      addresses in the router's DHCP settings.
- [ ] Set the PC's Ethernet network to **Private** in Windows (it is Public).
- [ ] Find a spot for the board with a steadier signal (-51 to -76 dBm where it is).
