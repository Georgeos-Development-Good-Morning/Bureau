// Bureau protocol v1 over WebSocket. See PROTOCOL.md at the repo root.
//
// One companion at a time. A socket must send a valid `hello` before anything
// else; after that its `stats`, `media` and `config` messages update the UI.
#include "hub_server.h"

#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

#include "cJSON.h"
#include "display.h"
#include "esp_heap_caps.h"
#include "esp_http_server.h"
#include "esp_log.h"
#include "esp_timer.h"
#include "sdkconfig.h"
#include "ota.h"
#include "shopping_web.h"
#include "ui.h"

static const char *TAG = "hub";

#define PROTOCOL_VERSION   1
#define FIRMWARE_VERSION   "0.1.0"
#define MAX_FRAME          (16 * 1024)
#define MAX_BINARY         (8 + 240 * 240 * 2)   // an album cover: header + RGB565 pixels
#define PREAUTH_MAX        2048      // a hello is small; don't buffer more before auth
#define ONLINE_TIMEOUT_MS  5000

static httpd_handle_t s_server;
static volatile int s_client = -1;
static volatile uint32_t s_last_rx_ms;

static uint32_t now_ms(void)
{
    return (uint32_t)(esp_timer_get_time() / 1000);
}

// ---- sending -----------------------------------------------------------------
// httpd sockets must be written from the httpd task, so every send is queued.

typedef struct {
    int fd;
    bool close_after;
    size_t len;
    char data[];
} send_job_t;

static void send_work(void *arg)
{
    send_job_t *job = arg;
    httpd_ws_frame_t f = {
        .type = HTTPD_WS_TYPE_TEXT,
        .payload = (uint8_t *)job->data,
        .len = job->len,
        .final = true,
    };
    httpd_ws_send_frame_async(s_server, job->fd, &f);
    if (job->close_after) {
        httpd_sess_trigger_close(s_server, job->fd);
    }
    free(job);
}

static void send_to(int fd, cJSON *msg, bool close_after)
{
    char *json = cJSON_PrintUnformatted(msg);
    cJSON_Delete(msg);
    if (!json || !s_server || fd < 0) {
        free(json);
        return;
    }
    size_t len = strlen(json);
    send_job_t *job = malloc(sizeof(send_job_t) + len + 1);
    if (job) {
        job->fd = fd;
        job->close_after = close_after;
        job->len = len;
        memcpy(job->data, json, len + 1);
        if (httpd_queue_work(s_server, send_work, job) != ESP_OK) free(job);
    }
    free(json);
}

static cJSON *envelope(const char *type, cJSON **data_out)
{
    cJSON *msg = cJSON_CreateObject();
    cJSON_AddNumberToObject(msg, "v", PROTOCOL_VERSION);
    cJSON_AddStringToObject(msg, "type", type);
    *data_out = cJSON_AddObjectToObject(msg, "data");
    return msg;
}

static void send_error(int fd, const char *code)
{
    cJSON *data;
    cJSON *msg = envelope("error", &data);
    cJSON_AddStringToObject(data, "code", code);
    send_to(fd, msg, true);
}

void hub_server_send_action(const char *kind, const char *id)
{
    cJSON *data;
    cJSON *msg = envelope("action", &data);
    cJSON_AddStringToObject(data, "kind", kind);
    cJSON_AddStringToObject(data, "id", id);
    send_to(s_client, msg, false);
}

// ---- receiving -----------------------------------------------------------------

// Compare without leaking how many leading characters matched.
static bool token_ok(const char *got);

bool hub_server_token_ok(const char *token)
{
    return token && token_ok(token);
}

static bool token_ok(const char *got)
{
    const char *want = CONFIG_BUREAU_TOKEN;
    size_t a = strlen(got), b = strlen(want);
    unsigned diff = a ^ b;
    for (size_t i = 0; i < a && i < b; i++) diff |= (unsigned char)got[i] ^ (unsigned char)want[i];
    return diff == 0;
}

static float num_or(const cJSON *obj, const char *key, float fallback)
{
    const cJSON *v = cJSON_GetObjectItemCaseSensitive(obj, key);
    return cJSON_IsNumber(v) ? (float)v->valuedouble : fallback;
}

static uint32_t parse_caps(const cJSON *arr)
{
    static const struct { const char *name; uint32_t bit; } map[] = {
        {"stats.cpu", CAP_STATS_CPU}, {"stats.ram", CAP_STATS_RAM}, {"stats.gpu", CAP_STATS_GPU},
        {"stats.disk", CAP_STATS_DISK}, {"stats.net", CAP_STATS_NET}, {"media", CAP_MEDIA},
        {"shortcuts", CAP_SHORTCUTS}, {"claude", CAP_CLAUDE}, {"transit", CAP_TRANSIT},
        {"github", CAP_GITHUB}, {"lights", CAP_LIGHTS},
        {"countdowns", CAP_COUNTDOWNS}, {"uptime", CAP_UPTIME},
    };
    uint32_t caps = 0;
    const cJSON *item;
    cJSON_ArrayForEach(item, arr) {
        if (!cJSON_IsString(item)) continue;
        for (size_t i = 0; i < sizeof(map) / sizeof(map[0]); i++) {
            if (strcmp(item->valuestring, map[i].name) == 0) caps |= map[i].bit;
        }
    }
    return caps;
}

static void on_hello(int fd, int v, const cJSON *data)
{
    if (v != PROTOCOL_VERSION) {
        send_error(fd, "bad_version");
        return;
    }
    const cJSON *token = cJSON_GetObjectItemCaseSensitive(data, "token");
    if (!cJSON_IsString(token) || !token_ok(token->valuestring)) {
        ESP_LOGW(TAG, "hello with bad token from fd %d", fd);
        send_error(fd, "bad_token");
        return;
    }

    int old = s_client;
    s_client = fd;
    s_last_rx_ms = now_ms();
    if (old >= 0 && old != fd) httpd_sess_trigger_close(s_server, old);

    const cJSON *comp = cJSON_GetObjectItemCaseSensitive(data, "companion");
    const cJSON *os = cJSON_GetObjectItemCaseSensitive(comp, "os");
    ESP_LOGI(TAG, "companion connected (%s)", cJSON_IsString(os) ? os->valuestring : "?");

    display_lock();
    ui_set_capabilities(parse_caps(cJSON_GetObjectItemCaseSensitive(data, "capabilities")));
    display_unlock();

    cJSON *wdata;
    cJSON *msg = envelope("welcome", &wdata);
    cJSON_AddStringToObject(wdata, "firmware", FIRMWARE_VERSION);
    cJSON *screen = cJSON_AddObjectToObject(wdata, "screen");
    cJSON_AddNumberToObject(screen, "w", 800);
    cJSON_AddNumberToObject(screen, "h", 480);
    send_to(fd, msg, false);
}

static void on_stats(const cJSON *data)
{
    const cJSON *cpu = cJSON_GetObjectItemCaseSensitive(data, "cpu");
    const cJSON *ram = cJSON_GetObjectItemCaseSensitive(data, "ram");
    const cJSON *gpu = cJSON_GetObjectItemCaseSensitive(data, "gpu");
    const cJSON *net = cJSON_GetObjectItemCaseSensitive(data, "net");
    const cJSON *disk = cJSON_GetObjectItemCaseSensitive(data, "disk");

    ui_stats_t s = {
        .cpu_load = num_or(cpu, "load", -1),
        .cpu_temp = num_or(cpu, "temp", -1),
        .ram_used_mb = (int)num_or(ram, "used_mb", 0),
        .ram_total_mb = (int)num_or(ram, "total_mb", 0),
        .gpu_load = num_or(gpu, "load", -1),
        .gpu_temp = num_or(gpu, "temp", -1),
        .vram_used_mb = (int)num_or(gpu, "vram_used_mb", 0),
        .vram_total_mb = (int)num_or(gpu, "vram_total_mb", 0),
        .net_down_kbps = num_or(net, "down_kbps", 0),
        .net_up_kbps = num_or(net, "up_kbps", 0),
        .disk_used_gb = num_or(disk, "used_gb", 0),
        .disk_total_gb = num_or(disk, "total_gb", 0),
    };
    s.ram_pct = s.ram_total_mb > 0 ? 100.0f * s.ram_used_mb / s.ram_total_mb : -1;

    display_lock();
    ui_set_stats(&s);
    display_unlock();
}

static void on_media(const cJSON *data)
{
    const cJSON *playing = cJSON_GetObjectItemCaseSensitive(data, "playing");
    const cJSON *title = cJSON_GetObjectItemCaseSensitive(data, "title");
    const cJSON *artist = cJSON_GetObjectItemCaseSensitive(data, "artist");
    ui_media_t m = {
        .playing = cJSON_IsTrue(playing),
        .title = cJSON_IsString(title) ? title->valuestring : NULL,
        .artist = cJSON_IsString(artist) ? artist->valuestring : NULL,
        .position_s = (int)num_or(data, "position_s", 0),
        .duration_s = (int)num_or(data, "duration_s", 0),
    };
    display_lock();
    ui_set_media(&m);
    display_unlock();
}

static void on_transit(const cJSON *data)
{
    // Too big for the stack of the web server task.
    static ui_transit_t t;
    memset(&t, 0, sizeof(t));
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "lines")) {
        if (t.n_lines >= UI_TRANSIT_LINES) break;
        const cJSON *id = cJSON_GetObjectItemCaseSensitive(item, "id");
        const cJSON *status = cJSON_GetObjectItemCaseSensitive(item, "status");
        const cJSON *text = cJSON_GetObjectItemCaseSensitive(item, "text");
        if (!cJSON_IsString(id) || !cJSON_IsString(status)) continue;
        ui_transit_line_t *line = &t.lines[t.n_lines++];
        strlcpy(line->id, id->valuestring, sizeof(line->id));
        line->status = strcmp(status->valuestring, "normal") == 0  ? UI_LINE_NORMAL
                       : strcmp(status->valuestring, "alert") == 0 ? UI_LINE_ALERT
                                                                   : UI_LINE_UNKNOWN;
        if (cJSON_IsString(text)) strlcpy(line->text, text->valuestring, sizeof(line->text));
    }
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "departures")) {
        if (t.n_deps >= UI_TRANSIT_DEPS) break;
        const cJSON *route = cJSON_GetObjectItemCaseSensitive(item, "route");
        const cJSON *label = cJSON_GetObjectItemCaseSensitive(item, "label");
        if (!cJSON_IsString(route)) continue;
        ui_transit_dep_t *dep = &t.deps[t.n_deps++];
        strlcpy(dep->route, route->valuestring, sizeof(dep->route));
        if (cJSON_IsString(label)) strlcpy(dep->label, label->valuestring, sizeof(dep->label));
        const cJSON *m;
        cJSON_ArrayForEach(m, cJSON_GetObjectItemCaseSensitive(item, "minutes")) {
            if (dep->n_minutes >= 3) break;
            if (cJSON_IsNumber(m)) dep->minutes[dep->n_minutes++] = (int)m->valuedouble;
        }
    }

    display_lock();
    ui_set_transit(&t);
    display_unlock();
}

static void on_github(const cJSON *data)
{
    static ui_github_t g;  // too big for the web server task's stack
    memset(&g, 0, sizeof(g));
    const cJSON *user = cJSON_GetObjectItemCaseSensitive(data, "user");
    if (cJSON_IsString(user)) strlcpy(g.user, user->valuestring, sizeof(g.user));
    g.total = (int)num_or(data, "total", 0);
    g.streak = (int)num_or(data, "streak", 0);
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "weeks")) {
        if (g.n_weeks >= UI_GH_WEEKS) break;
        if (!cJSON_IsString(item)) continue;
        // One digit per day, e.g. "0123400".
        const char *s = item->valuestring;
        int d = 0;
        for (; d < 7 && s[d] >= '0' && s[d] <= '4'; d++) g.level[g.n_weeks][d] = (uint8_t)(s[d] - '0');
        g.days[g.n_weeks++] = (uint8_t)d;
    }
    const cJSON *counts = cJSON_GetObjectItemCaseSensitive(data, "counts");
    g.prs = (int)num_or(counts, "prs", -1);
    g.reviews = (int)num_or(counts, "reviews", -1);
    g.issues = (int)num_or(counts, "issues", -1);
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "ci")) {
        if (g.n_ci >= UI_GH_REPOS) break;
        const cJSON *repo = cJSON_GetObjectItemCaseSensitive(item, "repo");
        const cJSON *status = cJSON_GetObjectItemCaseSensitive(item, "status");
        if (!cJSON_IsString(repo)) continue;
        strlcpy(g.ci[g.n_ci].repo, repo->valuestring, sizeof(g.ci[0].repo));
        const char *st = cJSON_IsString(status) ? status->valuestring : "";
        g.ci[g.n_ci].status = strcmp(st, "success") == 0   ? UI_CI_SUCCESS
                              : strcmp(st, "failure") == 0 ? UI_CI_FAILURE
                              : strcmp(st, "running") == 0 ? UI_CI_RUNNING
                                                           : UI_CI_UNKNOWN;
        g.n_ci++;
    }

    display_lock();
    ui_set_github(&g);
    display_unlock();
}

static void on_lights(const cJSON *data)
{
    ui_light_t lights[UI_MAX_LIGHTS];
    memset(lights, 0, sizeof(lights));
    int n = 0;
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "lights")) {
        if (n >= UI_MAX_LIGHTS) break;
        const cJSON *id = cJSON_GetObjectItemCaseSensitive(item, "id");
        const cJSON *name = cJSON_GetObjectItemCaseSensitive(item, "name");
        const cJSON *kind = cJSON_GetObjectItemCaseSensitive(item, "kind");
        const cJSON *on = cJSON_GetObjectItemCaseSensitive(item, "on");
        if (!cJSON_IsString(id)) continue;
        ui_light_t *l = &lights[n++];
        strlcpy(l->id, id->valuestring, sizeof(l->id));
        strlcpy(l->name, cJSON_IsString(name) ? name->valuestring : id->valuestring, sizeof(l->name));
        l->scene = cJSON_IsString(kind) && strcmp(kind->valuestring, "scene") == 0;
        l->on = cJSON_IsBool(on) ? cJSON_IsTrue(on) : -1;  // null or missing = unknown
        l->brightness = (int)num_or(item, "brightness", -1);
    }

    display_lock();
    ui_set_lights(lights, n);
    display_unlock();
}

static void on_countdowns(const cJSON *data)
{
    ui_countdown_t events[UI_MAX_COUNTDOWNS];
    memset(events, 0, sizeof(events));
    int n = 0;
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "events")) {
        if (n >= UI_MAX_COUNTDOWNS) break;
        const cJSON *title = cJSON_GetObjectItemCaseSensitive(item, "title");
        const cJSON *date = cJSON_GetObjectItemCaseSensitive(item, "date");
        if (!cJSON_IsString(title)) continue;
        ui_countdown_t *e = &events[n++];
        strlcpy(e->title, title->valuestring, sizeof(e->title));
        e->days = (int)num_or(item, "days", 0);
        // "2026-12-15": only the month and day are shown.
        if (cJSON_IsString(date) && strlen(date->valuestring) >= 10) {
            e->month = atoi(date->valuestring + 5);
            e->day = atoi(date->valuestring + 8);
        }
    }
    display_lock();
    ui_set_countdowns(events, n);
    display_unlock();
}

static void on_uptime(const cJSON *data)
{
    ui_site_t sites[UI_MAX_SITES];
    memset(sites, 0, sizeof(sites));
    int n = 0;
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "sites")) {
        if (n >= UI_MAX_SITES) break;
        const cJSON *name = cJSON_GetObjectItemCaseSensitive(item, "name");
        if (!cJSON_IsString(name)) continue;
        strlcpy(sites[n].name, name->valuestring, sizeof(sites[n].name));
        sites[n].up = cJSON_IsTrue(cJSON_GetObjectItemCaseSensitive(item, "up"));
        sites[n].ms = (int)num_or(item, "ms", 0);
        n++;
    }
    display_lock();
    ui_set_sites(sites, n);
    display_unlock();
}

static void on_claude(const cJSON *data)
{
    ui_claude_t c;
    memset(&c, 0, sizeof(c));
    const cJSON *session = cJSON_GetObjectItemCaseSensitive(data, "session");
    const cJSON *week = cJSON_GetObjectItemCaseSensitive(data, "week");
    c.session_pct = cJSON_IsObject(session) ? (int)num_or(session, "pct", -1) : -1;
    c.session_reset_min = cJSON_IsObject(session) ? (int)num_or(session, "resets_in_min", -1) : -1;
    c.week_pct = cJSON_IsObject(week) ? (int)num_or(week, "pct", -1) : -1;
    c.week_reset_min = cJSON_IsObject(week) ? (int)num_or(week, "resets_in_min", -1) : -1;
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "waiting")) {
        if (c.n_waiting >= UI_CLAUDE_WAITING) break;
        const cJSON *project = cJSON_GetObjectItemCaseSensitive(item, "project");
        const cJSON *reason = cJSON_GetObjectItemCaseSensitive(item, "reason");
        if (!cJSON_IsString(project)) continue;
        const char *r = cJSON_IsString(reason) ? reason->valuestring : "";
        strlcpy(c.waiting[c.n_waiting].project, project->valuestring, sizeof(c.waiting[0].project));
        c.waiting[c.n_waiting].reason = strcmp(r, "permission") == 0 ? UI_WAIT_PERMISSION
                                        : strcmp(r, "question") == 0 ? UI_WAIT_QUESTION
                                                                     : UI_WAIT_INPUT;
        c.waiting[c.n_waiting].since_min = (int)num_or(item, "since_min", 0);
        c.n_waiting++;
    }
    display_lock();
    ui_set_claude(&c);
    display_unlock();
}

// Binary frames carry images. See "Binary frames" in PROTOCOL.md.
static void on_binary(const uint8_t *buf, size_t len)
{
    if (len < 8 || buf[0] != 'B' || buf[1] != 'A') return;
    int kind = buf[2], format = buf[3];
    int w = buf[4] | (buf[5] << 8), h = buf[6] | (buf[7] << 8);
    if (kind != 1 || format != 1) return;  // only album art in RGB565 so far
    display_lock();
    if (w > 0 && h > 0 && w <= 240 && h <= 240 && len == 8 + (size_t)w * h * 2) {
        ui_set_album_art(buf + 8, w, h);
    } else {
        ui_set_album_art(NULL, 0, 0);  // 0 x 0 means "no cover"
    }
    display_unlock();
}

static void on_config(const cJSON *data)
{
    ui_shortcut_t items[UI_MAX_SHORTCUTS] = {0};
    int n = 0;
    const cJSON *item;
    cJSON_ArrayForEach(item, cJSON_GetObjectItemCaseSensitive(data, "shortcuts")) {
        if (n >= UI_MAX_SHORTCUTS) break;
        const cJSON *id = cJSON_GetObjectItemCaseSensitive(item, "id");
        const cJSON *label = cJSON_GetObjectItemCaseSensitive(item, "label");
        if (!cJSON_IsString(id)) continue;
        strlcpy(items[n].id, id->valuestring, UI_ID_LEN);
        strlcpy(items[n].label, cJSON_IsString(label) ? label->valuestring : id->valuestring, UI_LABEL_LEN);
        n++;
    }
    const cJSON *lang = cJSON_GetObjectItemCaseSensitive(data, "lang");

    display_lock();
    ui_set_shortcuts(items, n);
    if (cJSON_IsString(lang)) ui_set_lang_fr(strcmp(lang->valuestring, "fr") == 0);
    display_unlock();
}

static void on_text(int fd, const char *text)
{
    cJSON *msg = cJSON_Parse(text);
    if (!msg) {
        ESP_LOGW(TAG, "bad JSON from fd %d", fd);
        return;
    }
    const cJSON *type = cJSON_GetObjectItemCaseSensitive(msg, "type");
    const cJSON *data = cJSON_GetObjectItemCaseSensitive(msg, "data");
    int v = (int)num_or(msg, "v", PROTOCOL_VERSION);

    if (!cJSON_IsString(type)) {
        // ignore
    } else if (fd != s_client) {
        if (strcmp(type->valuestring, "hello") == 0) on_hello(fd, v, data);
        else send_error(fd, "hello_required");
    } else {
        s_last_rx_ms = now_ms();
        const char *t = type->valuestring;
        if (strcmp(t, "stats") == 0) on_stats(data);
        else if (strcmp(t, "media") == 0) on_media(data);
        else if (strcmp(t, "config") == 0) on_config(data);
        else if (strcmp(t, "transit") == 0) on_transit(data);
        else if (strcmp(t, "github") == 0) on_github(data);
        else if (strcmp(t, "lights") == 0) on_lights(data);
        else if (strcmp(t, "countdowns") == 0) on_countdowns(data);
        else if (strcmp(t, "uptime") == 0) on_uptime(data);
        else if (strcmp(t, "claude") == 0) on_claude(data);
        else if (strcmp(t, "hello") == 0) on_hello(fd, v, data);
        // Unknown types are ignored on purpose (forward compatibility).
    }
    cJSON_Delete(msg);
}

// ---- http / ws plumbing ----------------------------------------------------------

static esp_err_t ws_handler(httpd_req_t *req)
{
    if (req->method == HTTP_GET) {
        return ESP_OK;  // handshake done
    }
    httpd_ws_frame_t frame = {0};
    esp_err_t err = httpd_ws_recv_frame(req, &frame, 0);
    if (err != ESP_OK) return err;
    int fd = httpd_req_to_sockfd(req);
    if (frame.len == 0) return ESP_OK;
    bool binary = frame.type == HTTPD_WS_TYPE_BINARY;
    if (binary && fd != s_client) return ESP_FAIL;  // images only from the signed-in companion
    if (frame.len > (binary ? MAX_BINARY : MAX_FRAME)) return ESP_FAIL;
    if (fd != s_client && frame.len > PREAUTH_MAX) return ESP_FAIL;

    uint8_t *buf = heap_caps_malloc(frame.len + 1, MALLOC_CAP_SPIRAM | MALLOC_CAP_8BIT);
    if (!buf) return ESP_ERR_NO_MEM;
    frame.payload = buf;
    err = httpd_ws_recv_frame(req, &frame, frame.len);
    if (err == ESP_OK && frame.type == HTTPD_WS_TYPE_TEXT) {
        buf[frame.len] = 0;
        on_text(fd, (char *)buf);
    } else if (err == ESP_OK && binary) {
        s_last_rx_ms = now_ms();
        on_binary(buf, frame.len);
    }
    free(buf);
    return err;
}

static void on_close(httpd_handle_t hd, int fd)
{
    if (fd == s_client) {
        s_client = -1;
        ESP_LOGI(TAG, "companion disconnected");
    }
    close(fd);
}

bool hub_server_pc_online(void)
{
    return s_client >= 0 && (uint32_t)(now_ms() - s_last_rx_ms) < ONLINE_TIMEOUT_MS;
}

void hub_server_start(void)
{
    httpd_config_t cfg = HTTPD_DEFAULT_CONFIG();
    cfg.stack_size = 8192;
    cfg.close_fn = on_close;
    cfg.lru_purge_enable = true;
    cfg.max_open_sockets = 6;  // the companion, plus a phone browser on the shopping page
    if (httpd_start(&s_server, &cfg) != ESP_OK) {
        ESP_LOGE(TAG, "http server failed to start");
        return;
    }
    static const httpd_uri_t ws = {
        .uri = "/ws", .method = HTTP_GET, .handler = ws_handler, .is_websocket = true,
    };
    httpd_register_uri_handler(s_server, &ws);
    shopping_web_register(s_server);  // the page at / and its API
    ota_register(s_server);           // POST /update
    ESP_LOGI(TAG, "listening on :80");
}
