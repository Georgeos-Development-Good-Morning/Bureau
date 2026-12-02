// The board's web server: the WebSocket at ws://<hostname>.local/ws for the PC companion,
// the shopping page and POST /update. This is the esp_http_server side of the hub: it
// carries frames to and from the session (hub_session.h), which decides what they mean.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

void hub_server_start(void);

// True once the web server (WebSocket, shopping page, POST /update) is up.
bool hub_server_running(void);

// After pair_forget(): ends the signed-in session if its token no longer signs in. Safe from
// any task (the check runs in the web server task).
void hub_server_revalidate(void);

// A socket that has shown a valid token gets the long receive timeout (big frames and OTA
// over weak Wi-Fi); until then it has a short one. Web server task only.
void hub_server_trust_socket(int fd);
// Absolute monotonic receive deadline. Zero clears it.
void hub_server_recv_deadline(int fd, int64_t deadline_us);

struct httpd_req;
// A request header's value copied to `out` (cap bytes, "" when absent or too long). Web server task only.
bool hub_server_req_hdr(struct httpd_req *req, const char *name, char *out, size_t cap);
// The numbers of a `diag` message (uptime, heap, reset reason, ...). The web server task only
// (it takes the display lock to count LVGL objects).
#include "hub_proto.h"
void hub_server_collect_diag(hub_diag_t *out);
// True if `token` signs a companion in (the menuconfig token or a paired one, compared in
// constant time). A wrong token pauses the address the request came from, and nobody else:
// within a second, every check from that address fails (hub_auth_t). Web server task only.
bool hub_server_req_token_ok(struct httpd_req *req, const char *token);
// The address the request came from, as hub_port_peer() gives it (0 = unknown). Web server task only.
uint32_t hub_server_req_peer(struct httpd_req *req);
