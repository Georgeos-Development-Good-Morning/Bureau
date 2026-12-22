// The board's web server. See hub_server.h.
//
// This file is the transport: it owns the sockets (esp_http_server), receives WebSocket
// frames and hands them to the session (hub_session.c), and writes what the session queues.
// It decides nothing about the protocol.
//
// Two servers: HTTP on port 80 (the phone's shopping page only; /ws, /update and /debug get a
// refusal there) and HTTPS on 443 with the board's own certificate (tls_identity.c) for /ws,
// /update and /debug. Which route each serves, and who may call it,
// is one table (HUB_ROUTES, hub_routes.c) and one decision (hub_route_gate, docs/adr/0004).
// Each server runs its own task, so every call into the
// session goes through session_lock: the session is single-threaded by contract (docs/adr/0001)
// and handles one message at a time (hub_messages.c's one buffer). A socket is written from the
// task of the server that owns it.
#include "hub_server.h"

#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <sys/time.h>
#include <unistd.h>

#include "debug_web.h"
#include "diag.h"
#include "esp_app_desc.h"
#include "esp_heap_caps.h"
#include "esp_http_server.h"
#include "esp_https_server.h"
#include "esp_log.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "hub_session.h"
#include "hub_routes.h"
#include "hub_sockets.h"
#include "net.h"
#include "ota.h"
#include "ota_ask.h"
#include "pair.h"
#include "sdkconfig.h"
#include "shopping_web.h"
#include "settings.h"
#include "tls_identity.h"
#include "ui_model.h"

static const char *TAG = "hub";

static httpd_handle_t s_server;   // HTTP, port 80
static httpd_handle_t s_tls;      // HTTPS, port 443; NULL without an identity
static bool s_healthy;

// Serialises the two server tasks' calls into the session (see the top of this file).
static SemaphoreHandle_t s_session_lock;
static void session_lock(void) { xSemaphoreTakeRecursive(s_session_lock, portMAX_DELAY); }
static void session_unlock(void) { xSemaphoreGiveRecursive(s_session_lock); }

// The deadline timer and both server tasks share the socket table (hub_sockets.c: its rules
// have host tests). The mutex keeps shutdown and removal ordered so shutdown cannot hit a
// recycled fd: every shutdown happens with it held.
//
// Each server has one task, and httpd's receive timeout (SO_RCVTIMEO) restarts with every byte:
// a peer that trickles a request line, a header or a frame a byte at a time holds the task for as
// long as it likes. So every socket gets an absolute deadline when it opens (and the HTTPS
// listener's sockets one for their handshake, before they open); the 250 ms timer shuts a socket
// whose deadline passed, which wakes the blocked recv (lwIP posts to its receive box). Signing in
// (a hello, or a token on /update and /debug) clears it (hub_server_trust_socket).
#define PREAUTH_TIMEOUT_US (5 * 1000 * 1000)
static hub_sockets_t s_owned;
static SemaphoreHandle_t s_owned_lock;

static hub_socket_t socket_owner(int fd)
{
    xSemaphoreTake(s_owned_lock, portMAX_DELAY);
    hub_socket_t copy = hub_sockets_find(&s_owned, fd);
    xSemaphoreGive(s_owned_lock);
    return copy;
}

static uint64_t fd_conn_gen(int fd, httpd_handle_t hd)
{
    hub_socket_t sock = socket_owner(fd);
    return sock.owner == hd ? sock.conn_gen : 0;
}

static void shut_fd(int fd) { shutdown(fd, SHUT_RDWR); }

static void shutdown_owned(int fd, httpd_handle_t hd, uint64_t conn_gen)
{
    xSemaphoreTake(s_owned_lock, portMAX_DELAY);
    if (hub_sockets_may_shut(&s_owned, fd, hd, conn_gen)) shut_fd(fd);
    xSemaphoreGive(s_owned_lock);
}

bool hub_port_is_tls(int fd)
{
    return s_tls && socket_owner(fd).owner == s_tls;
}

uint64_t hub_port_conn_gen(int fd) { return socket_owner(fd).conn_gen; }

void hub_server_recv_deadline(int fd, int64_t deadline_us)
{
    xSemaphoreTake(s_owned_lock, portMAX_DELAY);
    hub_sockets_set_deadline(&s_owned, fd, deadline_us);
    xSemaphoreGive(s_owned_lock);
}

// ---- the session's transport seam (hub_session.h) -------------------------------------------
bool hub_port_firmware_on_trial(void)
{
    return ota_firmware_on_trial();
}

uint32_t hub_port_now_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

// The peer's IPv4 address, as the key of its wrong-token pause (network byte order; it is
// only compared). 0 when it can't be told (or isn't IPv4): those peers share one pause.
static uint32_t peer_addr(int fd)
{
    struct sockaddr_storage ss;
    socklen_t len = sizeof(ss);
    memset(&ss, 0, sizeof(ss));
    if (fd < 0 || getpeername(fd, (struct sockaddr *)&ss, &len) != 0) return 0;
    if (ss.ss_family == AF_INET) {
        struct sockaddr_in in;
        memcpy(&in, &ss, sizeof(in));
        return in.sin_addr.s_addr;
    }
#if CONFIG_LWIP_IPV6
    if (ss.ss_family == AF_INET6) {
        // With IPv6 in lwIP the server's socket is an IPv6 one, and a computer on IPv4
        // shows up as ::ffff:a.b.c.d.
        static const uint8_t mapped[12] = {0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0xFF, 0xFF};
        struct sockaddr_in6 in6;
        memcpy(&in6, &ss, sizeof(in6));
        if (memcmp(in6.sin6_addr.s6_addr, mapped, sizeof(mapped)) == 0) {
            uint32_t v4;
            memcpy(&v4, in6.sin6_addr.s6_addr + sizeof(mapped), sizeof(v4));
            return v4;
        }
    }
#endif
    return 0;
}

uint32_t hub_port_peer(int fd) { return peer_addr(fd); }

// httpd sockets must be written from their server's task, so every send is queued there.
typedef struct {
    httpd_handle_t hd;
    int fd;
    uint64_t conn_gen;
    bool close_after;
    bool companion;    // meant for the signed-in companion, in the session `session`
    uint32_t session;
    size_t len;
    char data[];
} send_job_t;

static void send_work(void *arg)
{
    send_job_t *job = arg;
    // The socket may have closed, and its number been reused by a plain HTTP
    // request (the shopping page), since this job was queued.
    bool deliver = job->conn_gen && fd_conn_gen(job->fd, job->hd) == job->conn_gen &&
                   httpd_ws_get_fd_info(job->hd, job->fd) == HTTPD_WS_CLIENT_WEBSOCKET;
    // Or by another WebSocket: the session says whether this frame is still wanted.
    session_lock();
    if (!hub_session_send_ok(job->fd, job->conn_gen, job->companion, job->session)) deliver = false;
    session_unlock();
    if (deliver) {
        httpd_ws_frame_t f = {
            .type = HTTPD_WS_TYPE_TEXT,
            .payload = (uint8_t *)job->data,
            .len = job->len,
            .final = true,
        };
        // A frame that failed may be half out: whatever followed it would be read as its rest.
        bool sent = httpd_ws_send_frame_async(job->hd, job->fd, &f) == ESP_OK;
        // Shutdown wakes the listener without queueing another operation on
        // an IDF session slot that may be recycled before the close runs.
        if (!sent || job->close_after) shutdown_owned(job->fd, job->hd, job->conn_gen);
    }
    hub_memzero(job->data, job->len + 1);
    free(job);
}

bool hub_port_send(int fd, const char *json, size_t len, bool close_after, bool companion, uint32_t session)
{
    if (fd < 0) return false;
    hub_socket_t sock = socket_owner(fd);
    if (!sock.conn_gen) return false;
    bool queued = false;
    send_job_t *job = json ? malloc(sizeof(send_job_t) + len + 1) : NULL;
    if (job) {
        job->hd = sock.owner;
        job->conn_gen = sock.conn_gen;
        job->fd = fd;
        job->close_after = close_after;
        job->companion = companion;
        job->session = session;
        job->len = len;
        memcpy(job->data, json, len + 1);
        queued = httpd_queue_work(sock.owner, send_work, job) == ESP_OK;
        if (!queued) {
            hub_memzero(job->data, len + 1);
            free(job);
        }
    }
    // Out of memory: the message is lost, but a socket meant to close still closes.
    if (!queued && close_after) shutdown_owned(fd, sock.owner, sock.conn_gen);
    return queued;
}

void hub_port_close(int fd)
{
    hub_socket_t sock = socket_owner(fd);
    shutdown_owned(fd, sock.owner, sock.conn_gen);
}

void hub_port_trust(int fd) { hub_server_trust_socket(fd); }

void hub_port_revalidate_soon(void) { hub_server_revalidate(); }

// ---- requests to the web server -------------------------------------------------------------
bool hub_server_req_token_ok(struct httpd_req *req, const char *token)
{
    session_lock();   // the wrong-token pauses are the session's
    bool ok = hub_session_token_ok(peer_addr(httpd_req_to_sockfd(req)), token);
    session_unlock();
    return ok;
}

uint32_t hub_server_req_peer(struct httpd_req *req)
{
    return peer_addr(httpd_req_to_sockfd(req));
}

bool hub_server_req_hdr(struct httpd_req *req, const char *name, char *out, size_t cap)
{
    out[0] = 0;
    return httpd_req_get_hdr_value_len(req, name) < cap && httpd_req_get_hdr_value_str(req, name, out, cap) == ESP_OK;
}

// Host header against the board's own name and address (hub_host_allowed). Absent: true.
static bool host_ok(httpd_req_t *req)
{
    char host[96];
    size_t n = httpd_req_get_hdr_value_len(req, "Host");
    if (n == 0) return true;
    if (n >= sizeof(host) || httpd_req_get_hdr_value_str(req, "Host", host, sizeof(host)) != ESP_OK) return false;
    char ip[NET_IP_LEN];
    net_ip_copy(ip, sizeof(ip));
    return hub_host_allowed(host, CONFIG_BUREAU_HOSTNAME, ip);
}

// ---- the routes -----------------------------------------------------------------------------
// Every route the board serves, and which listener serves it, is a row of HUB_ROUTES
// (hub_routes.c, checked by the host tests). The handlers live in the modules that own the
// features; the listeners are registered from that table alone.
static esp_err_t ws_handler(httpd_req_t *req);

static esp_err_t (*const HANDLERS[HUB_H_COUNT])(httpd_req_t *req) = {
    [HUB_H_WS] = ws_handler,
#ifdef CONFIG_BUREAU_SHOPPING
    [HUB_H_SHOPPING_PAGE] = shopping_page_handler,
    [HUB_H_SHOPPING_LIST] = shopping_list_handler,
    [HUB_H_SHOPPING_COMMAND] = shopping_command_handler,
#endif
    [HUB_H_UPDATE] = ota_update_handler,
    [HUB_H_UPDATE_REQUEST] = ota_ask_request_handler,
    [HUB_H_UPDATE_STATUS] = ota_ask_status_handler,
    [HUB_H_DEBUG_SCREENSHOT] = debug_screenshot_handler,
    [HUB_H_DEBUG_PERF] = debug_perf_handler,
};

static bool token_from_header(void *ctx)
{
    httpd_req_t *req = ctx;
    char token[sizeof(CONFIG_BUREAU_TOKEN) > 80 ? sizeof(CONFIG_BUREAU_TOKEN) : 80] = "";
    esp_err_t err = httpd_req_get_hdr_value_str(req, "X-Bureau-Token", token, sizeof(token));
    if (err == ESP_ERR_NOT_FOUND) return false;  // none sent: nothing was guessed
    // A wrong token pauses this sender only. One too long to be a token (NULL) is wrong as well:
    // left out, it would be a guess that costs nothing.
    bool ok = hub_server_req_token_ok(req, err == ESP_OK ? token : NULL);
    hub_memzero(token, sizeof(token));
    return ok;
}

// The one adapter between esp_http_server and hub_route_gate: reads the headers, asks, and sends
// the refusal. True when the request may go on.
static bool route_enter(httpd_req_t *req, const hub_route_t *route)
{
    // An Origin or Host that doesn't fit is not one of ours: pass something that fails the checks.
    char origin[96] = "", host[96] = "";
    size_t olen = httpd_req_get_hdr_value_len(req, "Origin");
    if (olen >= sizeof(origin)) strcpy(origin, "?");
    else if (olen) httpd_req_get_hdr_value_str(req, "Origin", origin, sizeof(origin));
    if (httpd_req_get_hdr_value_len(req, "Host") < sizeof(host)) httpd_req_get_hdr_value_str(req, "Host", host, sizeof(host));
    const char *fetch_value;
    size_t fetch_len;
    bool sec_fetch = httpd_req_get_hdr_value_str_ptr(req, "Sec-Fetch-Mode", &fetch_value, &fetch_len) == ESP_OK ||
                     httpd_req_get_hdr_value_str_ptr(req, "Sec-Fetch-Site", &fetch_value, &fetch_len) == ESP_OK;
    hub_gate_in_t in = {
        .kind = route->kind,
        .tls = s_tls && req->handle == s_tls,
        .sec_fetch = sec_fetch,
        .plain_ok = route->plain,
        .origin = origin,
        .host = host,
        .host_ok = host_ok(req),
        .paired = !pair_no_credentials(),
        .enabled = route->kind != HUB_ROUTE_DEBUG || settings_on(SET_DEBUG),
    };
    hub_gate_t g = hub_route_gate(&in, token_from_header, req);
    if (g.status == 0) return true;
    ESP_LOGW(TAG, "%s refused (%d): %s", route->path, g.status, g.why);
    httpd_resp_set_hdr(req, "Connection", "close");  // and closed: the handler returns ESP_FAIL
    if (g.status == 403) httpd_resp_send_err(req, HTTPD_403_FORBIDDEN, g.why);
    else if (g.status == 401) httpd_resp_send_err(req, HTTPD_401_UNAUTHORIZED, g.why);
    else {
        httpd_resp_set_status(req, g.status == 421 ? "421 Misdirected Request" : "400 Bad Request");
        httpd_resp_set_type(req, "text/plain");
        httpd_resp_sendstr(req, g.why);
    }
    return false;
}

// What every route but the WebSocket is registered with: the gate, then the route's handler. A
// token route signs the socket in; a reply to someone not signed in closes it (its deadline
// would otherwise only end an idle keep-alive later).
static esp_err_t route_dispatch(httpd_req_t *req)
{
    const hub_route_t *route = req->user_ctx;
    if (!route_enter(req, route)) return ESP_FAIL;
    int fd = httpd_req_to_sockfd(req);
    hub_after_gate_t after = hub_route_after_gate(route->kind);
    if (after == HUB_AFTER_TRUST) hub_server_trust_socket(fd);
    if (after == HUB_AFTER_CLOSE) httpd_resp_set_hdr(req, "Connection", "close");
    esp_err_t err = HANDLERS[route->handler](req);
    // esp_http_server doesn't act on the header itself; queued, the close runs after this request.
    if (after == HUB_AFTER_CLOSE && err == ESP_OK) httpd_sess_trigger_close(req->handle, fd);
    return err;
}

// What a listener answers for a path it has no route for. Port 80 names the reason for the
// routes only :443 serves (a computer paired before TLS still knocks there); either way the
// socket is closed (ESP_FAIL), as httpd's own 404 does.
static esp_err_t not_found(httpd_req_t *req, httpd_err_code_t code)
{
    (void)code;
    const char *why = req->handle == s_server ? hub_route_plain_refusal(req->uri) : NULL;
    httpd_resp_set_hdr(req, "Connection", "close");
    if (why) {
        ESP_LOGW(TAG, "%.64s refused on :80: %s", req->uri, why);  // the peer chose the URI
        httpd_resp_send_err(req, HTTPD_403_FORBIDDEN, why);
    } else {
        httpd_resp_send_err(req, HTTPD_404_NOT_FOUND, "no such page");
    }
    return ESP_FAIL;
}

// Browsers let any web page open a WebSocket to any host but always say which page did it; the
// companion sends no Origin. Other sites' pages are refused here, before the handshake is
// answered (they could guess tokens and pairing codes, and hold the server's one task), and so
// is a page that re-pointed its own name at the board (DNS rebinding). ESP-IDF never calls the
// URI handler for the handshake itself, so the gate for /ws can only live in this callback.
#ifndef CONFIG_HTTPD_WS_PRE_HANDSHAKE_CB_SUPPORT
#error "CONFIG_HTTPD_WS_PRE_HANDSHAKE_CB_SUPPORT must be on: browser pages are refused in that callback"
#endif
// esp_http_server sets req->user_ctx (the route's row) before it calls this.
static esp_err_t ws_pre_handshake(httpd_req_t *req)
{
    if (!route_enter(req, req->user_ctx)) return ESP_FAIL;
    hub_server_recv_deadline(httpd_req_to_sockfd(req), esp_timer_get_time() + PREAUTH_TIMEOUT_US);
    return ESP_OK;
}

static bool route_served(const hub_route_t *r, bool tls) { return tls ? r->tls : r->plain; }

static bool register_routes(httpd_handle_t server, bool tls)
{
    bool ok = true;
    for (size_t i = 0; i < HUB_ROUTE_COUNT; i++) {
        const hub_route_t *r = &HUB_ROUTES[i];
        if (!route_served(r, tls)) continue;
        if (!HANDLERS[r->handler]) {  // a row for a feature this build left out (test_routes.c)
            ESP_LOGE(TAG, "%s has no handler in this build: not served", r->path);
            ok = false;
            continue;
        }
        httpd_uri_t uri = {.uri = r->path, .method = r->post ? HTTP_POST : HTTP_GET, .handler = route_dispatch,
                           .user_ctx = (void *)r};
        if (r->websocket) {
            uri.handler = HANDLERS[r->handler];
            uri.is_websocket = true;
            uri.ws_pre_handshake_cb = ws_pre_handshake;
        }
        esp_err_t err = httpd_register_uri_handler(server, &uri);
        if (err != ESP_OK) {
            ESP_LOGE(TAG, "%s not served on %s (%s)", r->path, tls ? ":443" : ":80", esp_err_to_name(err));
            ok = false;
        }
    }
    return ok;
}

// ---- http / ws plumbing ----------------------------------------------------------

static esp_err_t ws_handler(httpd_req_t *req)
{
    // A plain GET without the WebSocket upgrade (handshakes never reach this handler).
    if (req->method == HTTP_GET) {
        httpd_resp_set_hdr(req, "Connection", "close");
        httpd_resp_send_err(req, HTTPD_400_BAD_REQUEST, "WebSocket only");
        return ESP_FAIL;  // closed
    }
    int fd = httpd_req_to_sockfd(req);
    int64_t deadline = socket_owner(fd).deadline_us;
    if (deadline && esp_timer_get_time() >= deadline) return ESP_FAIL;
    httpd_ws_frame_t frame = {0};
    esp_err_t err = httpd_ws_recv_frame(req, &frame, 0);
    if (err != ESP_OK) return err;
    bool binary = frame.type == HTTPD_WS_TYPE_BINARY;
    // Too big, or an image from someone not signed in: refused before it is buffered.
    session_lock();
    bool wanted = hub_session_frame_ok(fd, binary, frame.len);
    session_unlock();
    if (!wanted) return ESP_FAIL;
    if (frame.len == 0) return ESP_OK;

    uint8_t *buf = heap_caps_malloc(frame.len + 1, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!buf) return ESP_ERR_NO_MEM;
    frame.payload = buf;
    const size_t buf_len = frame.len + 1;
    err = httpd_ws_recv_frame(req, &frame, frame.len);
    if (deadline && esp_timer_get_time() >= deadline) err = ESP_ERR_TIMEOUT;
    if (err == ESP_OK && !frame.final) {
        // Fragmented messages aren't reassembled; the companion never sends them.
        ESP_LOGW(TAG, "fragmented frame ignored");
    } else if (err == ESP_OK && frame.type == HTTPD_WS_TYPE_TEXT) {
        buf[frame.len] = 0;
        session_lock();
        hub_session_text(fd, (char *)buf, frame.len);
        session_unlock();
    } else if (err == ESP_OK && binary) {
        session_lock();
        hub_session_binary(fd, buf, frame.len);
        session_unlock();
    }
    if (!binary) hub_memzero(buf, buf_len);
    free(buf);
    return err;
}

static void on_close(httpd_handle_t hd, int fd)
{
    xSemaphoreTake(s_owned_lock, portMAX_DELAY);
    bool owned = hub_sockets_forget(&s_owned, fd, hd);
    // A failed handshake comes here before httpd closes the fd: the deadline timer (which shuts
    // under this mutex) is done with this number before it can be reused.
    hub_sockets_handshake_end(&s_owned, fd);
    xSemaphoreGive(s_owned_lock);
    // A failed TLS handshake (or rejected on_open) calls close_fn before the fd
    // is registered here, and httpd's accept error path closes new_fd itself.
    if (!owned) return;
    session_lock();
    hub_session_closed(fd);
    session_unlock();
    close(fd);
}

static void revalidate_work(void *arg)
{
    (void)arg;
    session_lock();
    hub_session_revalidate();
    session_unlock();
}

static bool s_revalidate_pending;

void hub_server_revalidate(void)
{
    if (!s_server) return;
    httpd_handle_t hd = socket_owner(hub_session_client_fd()).owner;
    if (hd && httpd_queue_work(hd, revalidate_work, NULL) != ESP_OK) {
        __atomic_store_n(&s_revalidate_pending, true, __ATOMIC_RELEASE);
    }
}

static void deadline_timer_cb(void *arg)
{
    (void)arg;
    int64_t now = esp_timer_get_time();
    // The HTTPS listener's sockets, handshaking ones included (httpd lists a socket from accept,
    // before its open_fn runs the handshake). Read unlocked, as httpd offers it; a number listed
    // here that closes before the mutex is taken is only ever shut after it has been listed
    // without a close for PREAUTH_TIMEOUT_US (on_close restarts its clock under the mutex).
    int tls_fds[HUB_SOCKETS_MAX];
    size_t tls_n = HUB_SOCKETS_MAX;
    if (!s_tls || httpd_get_client_list(s_tls, &tls_n, tls_fds) != ESP_OK) tls_n = 0;
    xSemaphoreTake(s_owned_lock, portMAX_DELAY);
    hub_sockets_expire(&s_owned, now, shut_fd);
    hub_sockets_handshakes(&s_owned, tls_fds, tls_n, now, PREAUTH_TIMEOUT_US, shut_fd);
    xSemaphoreGive(s_owned_lock);
    if (__atomic_exchange_n(&s_revalidate_pending, false, __ATOMIC_ACQ_REL)) hub_server_revalidate();
}

// ---- diagnostics -------------------------------------------------------------------
// The session says when a `diag` is due. Collected in the web server task (queued from a
// timer) so counting LVGL objects can take the display lock the way the message handlers do.
// The numbers come from diag.c.
#define DIAG_POLL_US  (5 * 1000 * 1000)

static void diag_work(void *arg)
{
    (void)arg;
    session_lock();
    bool due = hub_session_diag_due();
    session_unlock();
    if (!due) return;
    hub_diag_t d;
    diag_collect(&d);   // takes the display lock: not under session_lock
    session_lock();
    hub_session_send_diag(&d);
    session_unlock();
}

static void diag_timer_cb(void *arg)
{
    (void)arg;
    if (!s_server) return;
    // On the signed-in companion's own server (the HTTPS one, for a paired computer): diag_collect
    // reads the stack left in the task it runs in, which must be the task serving that companion.
    // Read without session_lock, as hub_server_revalidate() does: this runs in the esp_timer task,
    // which must not wait behind a server task's message (the 250 ms deadline timer shares it).
    // A socket number reused between this read and the lookup costs one wrong stack reading.
    int client = hub_session_client_fd();
    if (client < 0) return;
    httpd_handle_t hd = socket_owner(client).owner;
    if (hd) httpd_queue_work(hd, diag_work, NULL);
}

bool hub_server_running(void)
{
    return __atomic_load_n(&s_healthy, __ATOMIC_ACQUIRE);
}

// Receive timeouts. A 248 KB album cover over a weak link (seen at -72 dBm) can stall for more
// than 5 s mid-frame, which dropped the companion ("error in recv : 11"); a Wi-Fi OTA upload
// at -76 dBm needed the same. But httpd has one task: a peer that announces a frame and then
// sends nothing holds every other socket for the whole timeout. So a socket starts on the short
// one, and on a deadline (PREAUTH_TIMEOUT_US from on_open: the timeout alone restarts with each
// byte), and gets the long one with no deadline only once it has signed in (hello, or a token).
#define RECV_WAIT_S    12
#define PREAUTH_WAIT_S 5
// The HTTPS server's task stack (internal RAM): a TLS handshake needs more than plain HTTP's 8 KB.
#define TLS_STACK      10240

static void sock_recv_timeout(int fd, int s)
{
    struct timeval tv = {.tv_sec = s};
    if (fd >= 0) setsockopt(fd, SOL_SOCKET, SO_RCVTIMEO, &tv, sizeof(tv));
}

static esp_err_t on_open(httpd_handle_t hd, int fd)
{
    xSemaphoreTake(s_owned_lock, portMAX_DELAY);
    bool added = hub_sockets_add(&s_owned, fd, hd) != 0;
    if (added) hub_sockets_set_deadline(&s_owned, fd, esp_timer_get_time() + PREAUTH_TIMEOUT_US);
    xSemaphoreGive(s_owned_lock);
    if (!added) return ESP_FAIL;
    int client = hub_session_client_fd();
    if (client >= 0 && socket_owner(client).owner == hd) httpd_sess_update_lru_counter(hd, client);
    sock_recv_timeout(fd, PREAUTH_WAIT_S);
    return ESP_OK;
}

void hub_server_trust_socket(int fd)
{
    hub_server_recv_deadline(fd, 0);
    sock_recv_timeout(fd, RECV_WAIT_S);
}

// HTTPS on 443 with the board's own certificate: the routes of HUB_ROUTES with `tls`, never the shopping page
// (a phone browser would warn about the self-signed certificate on every visit).
static bool start_tls(void)
{
    size_t cl = 0, kl = 0;
    const uint8_t *crt = tls_identity_cert(&cl), *key = tls_identity_key(&kl);
    if (!crt || !key) {
        ESP_LOGE(TAG, "no TLS identity: HTTPS is off");
        return false;
    }
    httpd_ssl_config_t sc = HTTPD_SSL_CONFIG_DEFAULT();
    sc.servercert = crt;   // DER: copied by esp_https_server
    sc.servercert_len = cl;
    sc.prvtkey_pem = key;  // DER too, despite the name (mbedtls_pk_parse_key reads both)
    sc.prvtkey_len = kl;
    sc.httpd.stack_size = TLS_STACK;
    sc.httpd.open_fn = on_open;   // chained after the handshake by esp_https_server
    sc.httpd.close_fn = on_close;
    sc.httpd.lru_purge_enable = true;
    sc.httpd.max_open_sockets = 5;  // leave room for updates and other TLS requests
    sc.tls_handshake_timeout_ms = PREAUTH_WAIT_S * 1000;
    sc.httpd.recv_wait_timeout = PREAUTH_WAIT_S;
    sc.httpd.send_wait_timeout = RECV_WAIT_S;
    sc.httpd.max_uri_handlers = hub_route_slots(true);
    esp_err_t err = httpd_ssl_start(&s_tls, &sc);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "https server failed to start (%s)", esp_err_to_name(err));
        return false;
    }
    httpd_register_err_handler(s_tls, HTTPD_404_NOT_FOUND, not_found);
    if (!register_routes(s_tls, true)) return false;
    net_advertise_tls(443);
    ESP_LOGI(TAG, "listening on :443 (TLS)");
    return true;
}

void hub_server_start(void)
{
    static StaticSemaphore_t owned_lock_buf, session_lock_buf;
    s_owned_lock = xSemaphoreCreateMutexStatic(&owned_lock_buf);
    s_session_lock = xSemaphoreCreateRecursiveMutexStatic(&session_lock_buf);
    static const esp_timer_create_args_t deadline_args = {.callback = deadline_timer_cb, .name = "hub_deadline"};
    esp_timer_handle_t deadline_timer;
    if (esp_timer_create(&deadline_args, &deadline_timer) != ESP_OK) return;
    if (esp_timer_start_periodic(deadline_timer, 250 * 1000) != ESP_OK) {
        esp_timer_delete(deadline_timer);
        return;
    }
    const hub_session_config_t session = {
        .token = CONFIG_BUREAU_TOKEN,
        .hostname = CONFIG_BUREAU_HOSTNAME,
        .firmware = esp_app_get_description()->version,  // lives in the image
    };
    hub_session_init(&session);
    ota_ask_init();   // the question's state, before either server takes a request
    if (pair_no_credentials()) {
        ESP_LOGW(TAG, "no companion can sign in yet: pair a computer (Settings > Computer) "
                      "(firmware updates over Wi-Fi are refused until then)");
    }
    httpd_config_t cfg = HTTPD_DEFAULT_CONFIG();
    cfg.stack_size = 8192;
    cfg.open_fn = on_open;
    cfg.close_fn = on_close;
    cfg.lru_purge_enable = true;
    cfg.max_open_sockets = 6;  // the companion, plus a phone browser on the shopping page
    cfg.recv_wait_timeout = PREAUTH_WAIT_S;
    cfg.send_wait_timeout = RECV_WAIT_S;
    size_t plain_routes = hub_route_slots(false);
    cfg.max_uri_handlers = plain_routes ? plain_routes : 1;  // none without the shopping page; httpd wants one
    if (httpd_start(&s_server, &cfg) != ESP_OK) {
        ESP_LOGE(TAG, "http server failed to start");
        return;
    }
    httpd_register_err_handler(s_server, HTTPD_404_NOT_FOUND, not_found);
    bool http_ok = register_routes(s_server, false);
    bool tls_ok = start_tls();
    static const esp_timer_create_args_t diag_args = {.callback = diag_timer_cb, .name = "hub_diag"};
    esp_timer_handle_t diag_timer;
    if (esp_timer_create(&diag_args, &diag_timer) == ESP_OK) esp_timer_start_periodic(diag_timer, DIAG_POLL_US);
    __atomic_store_n(&s_healthy, http_ok && tls_ok, __ATOMIC_RELEASE);
    ESP_LOGI(TAG, "listening on :80");
}
