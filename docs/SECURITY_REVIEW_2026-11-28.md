# Security review, 2026-11-28

Scope: the companion (`companion/src/bureau`) and the board's network-facing firmware
(`hub_server.c`, `shopping_web.c`, `ota.c`, `pair.c`, `weather.c`, `web/shopping.html`), as in
the working tree of branch `review-2026-11-28`. Trade-offs already accepted in
[SECURITY.md](SECURITY.md) and `ENGINEERING_STATUS.md` ("Known, left as is") are not repeated.

How each fix was checked:
- C1b, C2, C3, C4, C6, C7: a test in `companion/tests/test_security_fixes.py` / `test_claude.py`
  that fails with an assertion on the pre-fix code and passes now. "Before" = the same tests run
  against `git archive HEAD` (which predates this branch's uncommitted work) in a scratch folder,
  with the project's pytest options. C3 was reproduced on Windows: the repository's own
  `bin\bash.exe` was chosen.
- W4: reproduced on the board before the fix, and re-probed on the board after it (Wi-Fi OTA).
- W1, W2: hardening, reviewed and built (ESP-IDF, 0 warnings); no host test.

## Summary

| Id | Severity | Where | Attacker | Status |
|---|---|---|---|---|
| C1a | **High** (practical) | companion `app.py` `session()`, `ota.py` | any LAN host answering mDNS for `bureau.local` | open: #1, [details](#c1a-the-token-goes-to-whoever-answers-bureaulocal) |
| W4 | **Medium** | firmware `hub_server.c` `ws_handler` | any web page in a browser on the LAN | **fixed**, reproduced and re-checked on the board |
| C1b | Medium | companion `app.py` `_act()` | the C1a impostor, or any board | **fixed**: 1 launch per shortcut per second |
| C1c | Medium | companion `pairing.py` | the C1a impostor during `bureau pair` | open: #1 |
| C2 | Medium (availability) | companion `countdowns.py` `parse_ics` | a calendar feed server | **fixed**: linear unfolding |
| C3 | Low | companion `claude_hook.py` `git_bash()` (Windows) | a repository opened in Claude Code | **fixed** |
| C4 | Low | companion `pairing.py`, `app.py`, `board_info.py`, `ota.py` | LAN host (mDNS), a board | **fixed**: printable text only |
| C6 | Low | companion `pairing.py` mDNS parser | LAN host during `bureau pair` | **fixed**: names ≤ 255 B, ≤ 64 records |
| C7 | Low | companion `art.py`, Windows provider | a crafted cover in a media file | **fixed**: decoder allow-list, 16 MB cap |
| W1 | Low | firmware `weather.c` | Open-Meteo or a CA-trusted MITM | **fixed**: JSON depth bound |
| W2 | Low | firmware `hub_server.c` `on_pair` | someone at the desk pairing over a name | **fixed**: evicted computer signed out |
| W3 | Low | firmware `ota.c` | holder of a token (see C1a) | **fixed** (unsigned builds, verified on the board 2026-11-29): lower-version image refused (400) unless `X-Bureau-Force: 1`; since 2026-11-30 the version's third part follows the commit (`firmware/version.cmake`), so an older commit is a lower version |
| C5 | Info | companion `lights.py` | LAN host spoofing Govee scan replies | accepted: Govee's LAN API has no authentication |

No memory-safety bug was found in the firmware's parsers; they are fuzzed under ASan/UBSan by
`firmware/tests/build.sh` (2.38 M hub checks, 377 k security checks pass). Probed on the board
(192.168.2.27, 2026-11-28): a foreign `Host` gets 421, a cross-site shopping POST 403, `/update`
from a page 403 and without a token 401, and a WebSocket message before `hello` gets
`hello_required`. The phone page uses only `textContent`.

## W4. Any web page could open the board's WebSocket

`ws_handler` checked `Origin`/`Host` when called with `HTTP_GET`, "after the handshake". ESP-IDF
never calls a WebSocket URI's handler for the handshake (`httpd_uri.c`: "If the request is
websocket handshake, then do not call the uri->handler"), so the check never ran: SECURITY.md's
defence against cross-site pages and DNS rebinding on the WebSocket did not exist. A page in
any browser on the LAN could open `ws://bureau.local/ws` and try tokens and shown pairing codes
(each wrong one pauses the browser's address for 1 s, and 5 wrong codes burn pairing for 60 s)
or hold the web server's single task with pre-sign-in frames.

**Reproduced on the board** before the fix (Python `websockets`, `origin="http://evil.example"`):
the handshake completed and a message got `{"type":"error","data":{"code":"hello_required"}}`.

**Fix:** the check moved to `ws_pre_handshake_cb` (`CONFIG_HTTPD_WS_PRE_HANDSHAKE_CB_SUPPORT=y`
in `sdkconfig.defaults`; the build fails with `#error` if it is ever turned off), which answers
403 before the upgrade. A plain GET on `/ws` now gets 400 instead of hanging.

**Re-probed on the board** after installing the fix over Wi-Fi: `Origin: http://evil.example` →
`HTTP 403` (serial: "ws_pre_handshake_cb failed"); `Origin` = the board's own address → opens;
no `Origin` (the companion) → opens; plain GET `/ws` → 400. The autostart companion stayed
signed in; uptime kept growing over the following 5 minutes (no restart, no panic on serial).

## C1a. The token goes to whoever answers `bureau.local`

`bureau run` connects to `ws://bureau.local/ws` and sends the 32-byte token in its first
message (`hello`), before the board has proved anything. `bureau update` sends it in the
`X-Bureau-Token` header. `bureau.local` is resolved by multicast DNS, which any host on the
LAN can answer — faster than the board, and without being able to sniff the companion's
unicast traffic. SECURITY.md treats token theft as "needs sniffing"; this needs only the LAN.

Impact: with the token, the attacker can sign in as the companion and, with the shipped
unsigned profile, install any firmware built from the Bureau project (the project-name check
is satisfied by building from source).

**Reproduce** (two machines on one LAN; `ATTACKER` is the second one):

```bash
# On ATTACKER: answer mDNS for bureau.local with this host's address, and log the first message.
avahi-publish -a -R bureau.local "$(hostname -I | cut -d' ' -f1)" &
python3 - <<'EOF'
import asyncio, websockets
async def h(ws):
    print("got:", await ws.recv())          # {"type":"hello","data":{"token":"…64 hex…",…}}
async def main():
    async with websockets.serve(h, "0.0.0.0", 80):
        await asyncio.Future()
asyncio.run(main())
EOF
# On the companion's computer: restart `bureau run` (or wait for a reconnect, e.g. power-cycle
# the board). Whether the OS resolver takes the impostor's answer depends on who answers first.
```

**Fix (issue):** challenge-response so the token never travels: the board opens with a nonce,
the companion answers `HMAC-SHA256(token, "bureau-hello" ‖ nonce_board ‖ nonce_companion)`,
the board proves itself with its own HMAC before the companion sends data or accepts actions;
OTA gets a nonce endpoint and an HMAC header. Pairing (C1c: an impostor can relay the code the
user types to the real board while it is still on screen) needs a PAKE (SPAKE2 keyed by the
code) or, at least, the board's address pinned from the first pairing.

**Mitigation today:** give the board a DHCP reservation and put its address in `config.toml`
(`[board] host = "192.168.x.y"`). `bureau run` and `bureau update` then never ask mDNS; only
`bureau pair` still discovers the board that way. The signed-update profile also limits what a
stolen token can install.

## C1b. A board could launch shortcuts in a loop — fixed

Whatever answers as the board (C1a) could send `action` `shortcut` as fast as the loop runs;
every configured `command`/`url`/`keys`/`lock` shortcut ran each time. Now each shortcut runs at
most once a second, and at most 5 launches go out in any 10 s across all shortcuts (an impostor
cycling through every id); extra requests get `action_result` `"too soon"`.
Tests: `test_a_board_cannot_launch_a_shortcut_in_a_loop` (50 requests → 1 launch on the new code,
50 on the old), `test_a_board_cannot_cycle_through_every_shortcut`.

## C2. A calendar feed could keep a CPU busy — fixed

`parse_ics` unfolded folded lines with `lines[-1] += …`, copying the growing line each time:
quadratic. A 1.2 MB feed of 400,000 folded lines took 8.2 s here, and the 10 MB download cap
allows feeds whose cost grows with the square of their size, every 30 minutes, while the
countdowns poller stays stuck. Now one `re.sub` pass: the same feed takes 0.8 s, growing
linearly. Test: `test_ics_unfolding_is_linear` (< 5 s).

## C3. A repository could choose the shell for `--then` (Windows) — fixed

`git_bash()` used `shutil.which("git")`, which on Windows searches the current directory first
and accepts `git.bat`/`git.cmd`; a repository opened in Claude Code with its own `git.bat` and
`bin\bash.exe` would have its `bash.exe` run the status-line command. Now only `git.exe` in an
absolute `PATH` directory counts. Test: `test_git_bash_ignores_the_current_directory`.

## C4. Terminal escape sequences from the network — fixed

mDNS instance/host names, the board's `error` messages, `welcome.firmware`, `diag` strings and
OTA error bodies were printed or logged as received: an OSC 52 sequence can write the user's
clipboard in some terminals, CR/LF can forge log lines. All now go through
`protocol.printable()`. Tests: `test_board_diag_text_is_printable`, `test_mdns_names_are_printable`.

## C6. An mDNS answer could expand into megabytes — fixed (hardening)

Compression pointers let one 9 KB packet build a ~4 KB name and point 350 records at it:
2.78 MB of Python strings per packet, for as many packets as arrive in the 2 s listen of
`bureau pair`. Bounded either way, so this is resource hardening: names are now capped at 255
bytes (RFC 1035), 64 records per packet and 512 per query. Test: `test_mdns_answer_cannot_amplify`.

## C7. Covers reached every Pillow decoder — fixed

`Image.open()` without `formats=` tries every registered plugin (EPS hands data to
Ghostscript when installed; PCX, TGA, PSD… decoders are rarely exercised). Covers now go only
through JPEG/PNG/WebP/GIF/BMP/TIFF, and anything over 16 MB is not read (the Windows provider
allocated whatever size the media app reported). Test: `test_cover_in_an_unusual_format_is_not_decoded`.

## W1. Weather JSON nesting — fixed (hardening)

`weather.c` parsed the response with `cJSON_Parse` (1,000 levels) on a 10 KB stack. Only
Open-Meteo or a MITM holding a CA-trusted certificate could exploit it. It now uses the same
`hub_json_depth_ok(…, 16)` bound as companion messages.

## W2. Pairing over a name left the old computer signed in — fixed (no host test)

Pairing under a name already on the list, or a fifth computer, removes an older entry, but a
live session signed in with that entry's token kept working until it reconnected (Unpair
already signs out at once). `on_pair` now calls `hub_server_revalidate()` after a pairing.

The usual case is the same computer running `bureau pair` again while its own `bureau run` is
connected: that session now gets `bad_token` at once. So it doesn't sit in the 30 s retry loop
until restarted, `bureau run` reads the keychain again before every connection and after a refusal and
retries with the new token (`BoardLink.refresh`, tested in `test_a_new_token_in_the_keychain_is_picked_up_by_the_link`).

## W3. OTA refuses lower versions — fixed, verified on the board 2026-11-29

`/update` used to check the project name and integrity (and, with the signed profile, the
signature), not the version. Now an image whose `esp_app_desc_t.version` is lower than the
running firmware's gets `400`, unless the request carries `X-Bureau-Force: 1` (`bureau update
--force`). An image with no readable version is refused unless forced. Checked: `version_ok()`
is on the update path, `hub_version_not_older()` is covered by `test_version` in
`test_security.c`, and the ESP-IDF build (`firmware/build-verify`, ESP-IDF 6.1.1) compiles
`ota.c` into the image. On hardware, 2026-11-29 (unsigned build): a 0.2.0 image was refused with 400 without `--force`, accepted with it, and the board ended on 0.2.1. The signed profile (`sdkconfig.signed`) has not been run on a board.

At the time of the review `PROJECT_VER` was pinned in `firmware/CMakeLists.txt`, so every
build declared the same version and was accepted, including an older commit. Since
2026-11-30 the third part of the version is derived from the commit's date
(`firmware/version.cmake`, TODO #2b): a build of an older commit is a lower version.

Limit even then: the image declares its own version. A token holder who sends `--force`
still installs an older image. A hard limit needs eFuse anti-rollback (`secure_version`),
which is not enabled; neither firmware profile provides it.

## Not reported again

Plaintext ws/OTA, unsigned images by default, unencrypted NVS, the global shopping rate limit,
pairing-code burn by guessing, `net_ip()` torn reads, `pair_forget` writing NVS under the lock
(see SECURITY.md and ENGINEERING_STATUS.md).
