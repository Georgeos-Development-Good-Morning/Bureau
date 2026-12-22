# Plan

What is done and verified is in `docs/ENGINEERING_STATUS.md`; the security findings are in
`docs/SECURITY_REVIEW_2026-11-28.md`. Issues: https://github.com/Georgeos-Development-Good-Morning/Bureau/issues
(labels: `P1`/`P2`/`P3` priority, `effort:S|M|L`, `hardware-test` = needs the board).

Order inside each step: quickest wins first.

## 1. Land what is built (now)

- [x] Commit the `review-2026-11-28` branch and merge it to `main` (done: the branch is already an ancestor of `main`).
- [x] #3 CI runs (since 2026-12-01): on pull requests and pushes to `main` (or by hand, a
  tick box per half), on GitHub's runners (Linux was on Blacksmith until 2026-12-18). (S)

## 2. Prove it on the board (P1, mostly waiting time)

- [x] #17 Board check for the architecture pass: done except memory after some hours (part of #4). (S)
- [ ] #6 Sleep / Standby / wake on the real panel. (S)
- [ ] #5 OTA rollback with a deliberately crashing image. (S)
- [ ] #4 Overnight stability run (baseline in the issue). (M)

## 3. Security (P1–P2)

- [x] #2 OTA refuses lower-version firmware unless forced. (S) Mechanism built; host test and
  ESP-IDF build pass; run on the board 2026-11-29. Only meaningful with #2b. Still open in the
  issue: the signed-profile `secure_version` box.
- [x] #2b The version's third part follows the commit (`firmware/version.cmake`: hours since
  2026-01-01 UTC), so an older commit is an older version with nothing to bump. ESP-IDF build
  and host test pass; not flashed. The next image on the board reports `0.2.8005` or later;
  older images then need `--force`. (S)
- [x] #1 The token no longer travels in the clear: every connection with it is encrypted and pinned
      (#15), so no challenge-response sign-in was built. (L)

## 4. Companion and sleep (P2)

- [x] #10 `bureau doctor` warns: two companions, weak signal, VPN multicast. (M)
- [ ] #7 `screen` message: no covers and slower stats while the screen is dark. Built 2026-12-14; the
      bytes saved are still to be measured on the board. (M)
- [ ] #12 Wi-Fi recovery after a router restart. (S)
- [ ] #11 Touch accuracy and frame times. (M)
- [ ] #16 Agents page: usage from every AI tool (omp providers, Codex, ...), not only Claude. (M)

## 5. Later (P3)

- [ ] #14 Morning window choice, persistent DND override, page eviction. Built 2026-12-15; board check owed. (S)
- [ ] #9 Wi-Fi power save while dark, measured. (S)
- [ ] #8 Lower panel pixel clock while dark, bench-tested. (M)
- [ ] #13 Hidden SSIDs, AZERTY keyboard. Built 2026-12-15; board check owed. (M)
- [ ] #15 Encrypted transport. (L) Phases 1-5 landed; phase 6 and the shopping page remain.

## Home network chores (no code)

- [ ] Give the Govee lights fixed `ip = "..."` entries in `config.toml`, and reserve their
      addresses in the router's DHCP settings.
- [ ] Set the PC's Ethernet network to **Private** in Windows (it is Public).
- [ ] Find a spot for the board with a steadier signal (-51 to -76 dBm where it is).
