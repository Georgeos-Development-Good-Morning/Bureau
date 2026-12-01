// The board's web server. See hub_server.h.
//
// This file is the transport: it owns the sockets (esp_http_server), receives WebSocket
// frames and hands them to the session (hub_session.c), and writes what the session queues.
// It decides nothing about the protocol.
//
// Two servers: HTTP on port 80 (the phone's shopping page, and until plaintext is switched off
// also /ws, /update and /debug) and HTTPS on 443 with the board's own certificate
// (tls_identity.c) for /ws, /update and /debug. Each runs its own task, so every call into the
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
#include "display.h"
#include "esp_app_desc.h"
#include "esp_heap_caps.h"
#include "esp_http_server.h"
#include "esp_https_server.h"
#include "esp_log.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/semphr.h"
#include "freertos/task.h"
#include "hub_session.h"
#include "net.h"
#include "ota.h"
#include "pair.h"
#include "sdkconfig.h"
#include "shopping_web.h"
#include "tls_identity.h"
#include "ui.h"

static const char *TAG = "hub";

static httpd_handle_t s_server;   // HTTP, port 80
static httpd_handle_t s_tls;      // HTTPS, port 443; NULL without an identity
static volatile bool s_running;

// Serialises the two server tasks' calls into the session (see the top of this file).
static SemaphoreHandle_t s_session_lock;
static void session_lock(void) { xSemaphoreTakeRecursive(s_session_lock, portMAX_DELAY); }
static void session_unlock(void) { xSemaphoreGiveRecursive(s_session_lock); }

// Which server each open socket belongs to: set in on_open, cleared in on_close, read from any
// task (the UI's taps reach hub_port_send() too), so under a spinlock. Socket numbers are unique
// across both servers while they are open.
#define MAX_OWNED 16   // both servers' open sockets (6 + 3) with room to spare
static struct {
    int fd;
    httpd_handle_t hd;
} s_owned[MAX_OWNED];
static portMUX_TYPE s_owned_mux = portMUX_INITIALIZER_UNLOCKED;

static void own(int fd, httpd_handle_t hd)   // hd NULL: the socket closed
{
    taskENTER_CRITICAL(&s_owned_mux);
    int slot = -1;
    for (int i = 0; i < MAX_OWNED; i++) {
        if (s_owned[i].hd && s_owned[i].fd == fd) slot = i;
        else if (slot < 0 && !s_owned[i].hd && hd) slot = i;
    }
    if (slot >= 0) {
        s_owned[slot].fd = fd;
        s_owned[slot].hd = hd;
    }
    taskEXIT_CRITICAL(&s_owned_mux);
}

static httpd_handle_t owner(int fd)
{
    httpd_handle_t hd = s_server;   // unknown (table full, or already closed): the HTTP server
    taskENTER_CRITICAL(&s_owned_mux);
    for (int i = 0; i < MAX_OWNED; i++) {
        if (s_owned[i].hd && s_owned[i].fd == fd) hd = s_owned[i].hd;
    }
    taskEXIT_CRITICAL(&s_owned_mux);
    return hd;
}

// ---- the session's transport seam (hub_session.h) -------------------------------------------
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
    bool deliver = httpd_ws_get_fd_info(job->hd, job->fd) == HTTPD_WS_CLIENT_WEBSOCKET;
    // Or by another WebSocket: the session says whether this frame is still wanted.
    session_lock();
    if (!hub_session_send_ok(job->fd, job->companion, job->session)) deliver = false;
    session_unlock();
    if (deliver) {
        httpd_ws_frame_t f = {
            .type = HTTPD_WS_TYPE_TEXT,
            .payload = (uint8_t *)job->data,
            .len = job->len,
            .final = true,
        };
        httpd_ws_send_frame_async(job->hd, job->fd, &f);
        if (job->close_after) httpd_sess_trigger_close(job->hd, job->fd);
    }
    free(job);
}

void hub_port_send(int fd, const char *json, size_t len, bool close_after, bool companion, uint32_t session)
{
    if (!s_server || fd < 0) return;
    httpd_handle_t hd = owner(fd);
    bool queued = false;
    send_job_t *job = json ? malloc(sizeof(send_job_t) + len + 1) : NULL;
    if (job) {
        job->hd = hd;
        job->fd = fd;
        job->close_after = close_after;
        job->companion = companion;
        job->session = session;
        job->len = len;
        memcpy(job->data, json, len + 1);
        queued = httpd_queue_work(hd, send_work, job) == ESP_OK;
        if (!queued) free(job);
    }
    // Out of memory: the message is lost, but a socket meant to close still closes.
    if (!queued && close_after) httpd_sess_trigger_close(hd, fd);
}

void hub_port_close(int fd) { httpd_sess_trigger_close(owner(fd), fd); }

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

bool hub_server_host_ok(struct httpd_req *req)
{
    char host[96];
    size_t n = httpd_req_get_hdr_value_len(req, "Host");
    if (n == 0) return true;
    if (n >= sizeof(host) || httpd_req_get_hdr_value_str(req, "Host", host, sizeof(host)) != ESP_OK) return false;
    return hub_host_allowed(host, CONFIG_BUREAU_HOSTNAME, net_ip());
}

// ---- http / ws plumbing ----------------------------------------------------------

// Browsers let any web page open a WebSocket to any host but always say which page did it; the
// companion sends no Origin. Other sites' pages are refused here, before the handshake is
// answered (they could guess tokens and pairing codes, and hold the server's one task), and so
// is a page that re-pointed its own name at the board (DNS rebinding: Origin and Host then
// match, but Host isn't the board's). ESP-IDF never calls the URI handler for the handshake
// itself, so this check can only live in the pre-handshake callback.
#ifndef CONFIG_HTTPD_WS_PRE_HANDSHAKE_CB_SUPPORT
#error "CONFIG_HTTPD_WS_PRE_HANDSHAKE_CB_SUPPORT must be on: browser pages are refused in that callback"
#endif
static esp_err_t ws_origin_check(httpd_req_t *req)
{
    char origin[96] = "", host[96] = "";
    size_t olen = httpd_req_get_hdr_value_len(req, "Origin");
    if (olen == 0) return ESP_OK;
    if (olen < sizeof(origin) && httpd_req_get_hdr_value_str(req, "Origin", origin, sizeof(origin)) == ESP_OK &&
        hub_server_host_ok(req) &&
        httpd_req_get_hdr_value_str(req, "Host", host, sizeof(host)) == ESP_OK && hub_same_origin(origin, host)) {
        return ESP_OK;
    }
    ESP_LOGW(TAG, "WebSocket from a web page on another site refused");
    httpd_resp_send_err(req, HTTPD_403_FORBIDDEN, "cross-site WebSocket");
    return ESP_FAIL;
}

static esp_err_t ws_handler(httpd_req_t *req)
{
    // A plain GET without the WebSocket upgrade (handshakes never reach this handler).
    if (req->method == HTTP_GET) return httpd_resp_send_err(req, HTTPD_400_BAD_REQUEST, "WebSocket only");
    httpd_ws_frame_t frame = {0};
    esp_err_t err = httpd_ws_recv_frame(req, &frame, 0);
    if (err != ESP_OK) return err;
    int fd = httpd_req_to_sockfd(req);
    if (frame.len == 0) return ESP_OK;
    bool binary = frame.type == HTTPD_WS_TYPE_BINARY;
    // Too big, or an image from someone not signed in: refused before it is buffered.
    session_lock();
    bool wanted = hub_session_frame_ok(fd, binary, frame.len);
    session_unlock();
    if (!wanted) return ESP_FAIL;

    uint8_t *buf = heap_caps_malloc(frame.len + 1, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!buf) return ESP_ERR_NO_MEM;
    frame.payload = buf;
    err = httpd_ws_recv_frame(req, &frame, frame.len);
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
    free(buf);
    return err;
}

static void on_close(httpd_handle_t hd, int fd)
{
    session_lock();
    hub_session_closed(fd);
    session_unlock();
    own(fd, NULL);
    close(fd);
}

static void revalidate_work(void *arg)
{
    (void)arg;
    session_lock();
    hub_session_revalidate();
    session_unlock();
}

void hub_server_revalidate(void)
{
    if (s_server) httpd_queue_work(s_server, revalidate_work, NULL);
}

// ---- diagnostics -------------------------------------------------------------------
// The session says when a `diag` is due. Collected in the web server task (queued from a
// timer) so counting LVGL objects can take the display lock the way the message handlers do.
#define DIAG_POLL_US  (5 * 1000 * 1000)

void hub_server_collect_diag(hub_diag_t *out)
{
    hub_diag_t d = {
        .firmware = esp_app_get_description()->version,
        .uptime_s = (uint32_t)(esp_timer_get_time() / 1000000),
        .internal_free = heap_caps_get_free_size(MALLOC_CAP_INTERNAL),
        .internal_min_free = heap_caps_get_minimum_free_size(MALLOC_CAP_INTERNAL),
        .internal_largest = heap_caps_get_largest_free_block(MALLOC_CAP_INTERNAL),
        .psram_free = heap_caps_get_free_size(MALLOC_CAP_SPIRAM),
        .psram_min_free = heap_caps_get_minimum_free_size(MALLOC_CAP_SPIRAM),
        .reset_reason = (int)esp_reset_reason(),
        .stack_free = (int)uxTaskGetStackHighWaterMark(NULL),  // bytes on ESP-IDF
    };
    wifi_ap_record_t ap;
    if (esp_wifi_sta_get_ap_info(&ap) == ESP_OK) d.rssi = ap.rssi;
    display_lock();
    d.lv_objects = ui_obj_count();
    display_unlock();
    *out = d;
}

static void diag_work(void *arg)
{
    (void)arg;
    session_lock();
    bool due = hub_session_diag_due();
    session_unlock();
    if (!due) return;
    hub_diag_t d;
    hub_server_collect_diag(&d);   // takes the display lock: not under session_lock
    session_lock();
    hub_session_send_diag(&d);
    session_unlock();
}

static void diag_timer_cb(void *arg)
{
    (void)arg;
    if (s_server && hub_session_signed_in()) httpd_queue_work(s_server, diag_work, NULL);
}

// hub_reset_reason_name() lists esp_reset_reason_t in order.
_Static_assert(ESP_RST_POWERON == 1 && ESP_RST_PANIC == 4 && ESP_RST_BROWNOUT == 9 && ESP_RST_CPU_LOCKUP == 15,
               "esp_reset_reason_t changed: update hub_reset_reason_name()");

bool hub_server_running(void)
{
    return s_running;
}

// Receive timeouts. A 248 KB album cover over a weak link (seen at -72 dBm) can stall for more
// than 5 s mid-frame, which dropped the companion ("error in recv : 11"); a Wi-Fi OTA upload
// at -76 dBm needed the same. But httpd has one task: a peer that announces a frame and then
// sends nothing holds every other socket for the whole timeout. So a socket starts on the short
// one and gets the long one only once it has signed in (hello, or the OTA token).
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
    own(fd, hd);
    sock_recv_timeout(fd, PREAUTH_WAIT_S);  // after httpd set cfg.recv_wait_timeout at accept
    return ESP_OK;
}

void hub_server_trust_socket(int fd) { sock_recv_timeout(fd, RECV_WAIT_S); }

// HTTPS on 443 with the board's own certificate: /ws, /update and /debug, never the shopping page
// (a phone browser would warn about the self-signed certificate on every visit).
static void start_tls(const httpd_uri_t *ws)
{
    size_t cl = 0, kl = 0;
    const uint8_t *crt = tls_identity_cert(&cl), *key = tls_identity_key(&kl);
    if (!crt || !key) {
        ESP_LOGW(TAG, "no TLS identity: HTTPS is off");
        return;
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
    sc.httpd.max_open_sockets = 3;   // the companion's WebSocket, an update's requests, one spare
    sc.httpd.recv_wait_timeout = PREAUTH_WAIT_S;   // also bounds a stalled handshake
    sc.httpd.send_wait_timeout = RECV_WAIT_S;
    esp_err_t err = httpd_ssl_start(&s_tls, &sc);
    if (err != ESP_OK) {
        ESP_LOGE(TAG, "https server failed to start (%s)", esp_err_to_name(err));
        s_tls = NULL;
        return;
    }
    httpd_register_uri_handler(s_tls, ws);
    ota_register(s_tls);
    debug_web_register(s_tls);
    net_advertise_tls(443);
    ESP_LOGI(TAG, "listening on :443 (TLS)");
}

void hub_server_start(void)
{
    s_session_lock = xSemaphoreCreateRecursiveMutex();
    const hub_session_config_t session = {
        .token = CONFIG_BUREAU_TOKEN,
        .hostname = CONFIG_BUREAU_HOSTNAME,
        .firmware = esp_app_get_description()->version,  // lives in the image
    };
    hub_session_init(&session);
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
    cfg.recv_wait_timeout = RECV_WAIT_S;  // on_open shortens it until the socket signs in
    cfg.send_wait_timeout = RECV_WAIT_S;
    if (httpd_start(&s_server, &cfg) != ESP_OK) {
        ESP_LOGE(TAG, "http server failed to start");
        return;
    }
    static const httpd_uri_t ws = {
        .uri = "/ws", .method = HTTP_GET, .handler = ws_handler, .is_websocket = true,
        .ws_pre_handshake_cb = ws_origin_check,
    };
    httpd_register_uri_handler(s_server, &ws);
#ifdef CONFIG_BUREAU_SHOPPING
    shopping_web_register(s_server);  // the page at / and its API
#endif
    ota_register(s_server);           // POST /update
    debug_web_register(s_server);     // GET /debug/screenshot and /debug/perf (when switched on)
    start_tls(&ws);
    static const esp_timer_create_args_t diag_args = {.callback = diag_timer_cb, .name = "hub_diag"};
    esp_timer_handle_t diag_timer;
    if (esp_timer_create(&diag_args, &diag_timer) == ESP_OK) esp_timer_start_periodic(diag_timer, DIAG_POLL_US);
    s_running = true;
    ESP_LOGI(TAG, "listening on :80");
}
