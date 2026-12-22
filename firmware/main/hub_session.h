// The hub session: who is signed in, and what each frame does. Implements PROTOCOL.md v1.
//
// One companion at a time. A socket must send a valid `hello` (or `pair`) before anything
// else; after that its messages update the UI (hub_messages.c). This module decides:
//   - sign-in: the token check, the pause after a wrong one (per peer address), pairing;
//   - which of two companions keeps the board (`busy`, `replaced`, `yield`);
//   - that what was queued for one session never reaches another (a session number that
//     goes up whenever the signed-in socket changes);
//   - the frame size limits before and after sign-in, and `diag` once a minute.
//
// It never touches a socket. Frames come in through the functions below and go out through
// the transport seam at the end of this file, so the same code runs on the board
// (hub_server.c carries the frames over esp_http_server) and in the host tests
// (firmware/tests/test_session.c carries them in memory).
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#include "hub_proto.h"

typedef struct {
    const char *token;     // the menuconfig token; "" and "change-me" sign nobody in
    const char *hostname;  // the board's name, sent in `paired`
    const char *firmware;  // the firmware version, sent in `welcome`
} hub_session_config_t;

// Before any frame. The strings must stay valid. Calling it again starts from nothing
// (nobody signed in, nobody paused): the host tests do.
void hub_session_init(const hub_session_config_t *cfg);

// ---- for the UI: safe from any task ---------------------------------------------------------
// True while a signed-in companion has sent something in the last 5 s.
bool hub_session_online(void);
// Which session is signed in (it goes up whenever the signed-in socket changes; 0 before the first).
// A new session starts from nothing on both sides.
uint32_t hub_session_number(void);
// The board went offline and dropped what the computer told it, and `session` is what
// hub_session_number() said before the board looked at the clock. Call it with the display lock
// held, as the UI task runs. If that same session then carries on, its first message is answered
// with `forgot` (once for each drop), so the computer sends everything again. Nothing is sent for
// a session that had no `welcome` yet, nor for one that has ended since.
void hub_session_dropped(uint32_t session);
// Sends an `action` to the companion (kind: "shortcut" | "media" | "light" | "agent" | "github"): only
// ui_actions_send() and, for a light, the page holding the tap ledger's action call it. Dropped if the
// companion has gone or changed by the time it would be sent.
void hub_session_send_action(const char *kind, const char *id);
// The screen went dark or came back on. The companion is told (`screen`, or `welcome` for one that
// signs in later) and sends less while it is dark. Call it with the display lock held, as the UI
// task runs: that is what keeps `screen` behind `welcome`.
void hub_session_set_screen(bool on);

// ---- frames in: the web server task only ----------------------------------------------------
// Whether a frame of `len` bytes from `fd` is worth receiving at all, asked before it is
// buffered: images only from the signed-in companion, and little from anyone else.
bool hub_session_frame_ok(int fd, bool binary, size_t len);
// A whole text frame (`len` bytes of JSON) or binary frame (an image) from `fd`.
void hub_session_text(int fd, const char *text, size_t len);
void hub_session_binary(int fd, const uint8_t *buf, size_t len);
// `fd` closed: if it was the companion's, nobody is signed in any more.
void hub_session_closed(int fd);
// Asked when a queued frame is about to be written: false if it was meant for a companion
// session that is no longer the one signed in (the frame is then dropped).
bool hub_session_send_ok(int fd, uint64_t conn_gen, bool companion, uint32_t session);
int hub_session_client_fd(void);
// After a paired computer was forgotten: a companion signed in with a token that no longer
// signs in is told `bad_token` and hung up on.
void hub_session_revalidate(void);
// A token on a request to the board's web server (POST /update), from the peer address
// `peer` (0 = unknown): true if it signs in. A wrong one pauses that peer, as in `hello`.
bool hub_session_token_ok(uint32_t peer, const char *token);
// `diag`: true when one is due (a few seconds after sign-in, then once a minute); the caller
// then collects the numbers and hands them to hub_session_send_diag(), which takes the display
// lock (the screen's state goes along).
bool hub_session_signed_in(void);
bool hub_session_diag_due(void);
void hub_session_send_diag(const hub_diag_t *d);

// ---- the transport seam ---------------------------------------------------------------------
// Implemented by hub_server.c on the board and by the host tests.
uint32_t hub_port_now_ms(void);   // a millisecond clock that may wrap around
bool hub_port_firmware_on_trial(void);  // this firmware is not kept yet: `welcome` and `busy` say so
bool hub_port_is_tls(int fd);
uint64_t hub_port_conn_gen(int fd);  // zero if closed
uint32_t hub_port_peer(int fd);   // the peer's address, only ever compared; 0 = unknown
// Queues one text frame for `fd`, to be written by the web server task, which first asks
// hub_session_send_ok(fd, conn_gen, companion, session). `close_after`: hang up once it is written.
// `json` is NULL when there was no memory to print it: nothing to write, but a socket meant
// to close still closes. False: the frame could not be queued and is lost.
bool hub_port_send(int fd, const char *json, size_t len, bool close_after, bool companion, uint32_t session);
void hub_port_close(int fd);      // hang up without an answer
void hub_port_trust(int fd);      // signed in: big frames may take longer over weak Wi-Fi
// Have hub_session_revalidate() run on the web server task, after the frame in hand.
void hub_port_revalidate_soon(void);
