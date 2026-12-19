// What the board is told: the data each message (and the board's own weather fetch) carries,
// as the parsers (hub_proto.c, weather.c) produce it and the model (ui_model.c) stores it.
// Types only, no UI: ui.h includes this and adds the commands that show them.
#pragma once

#include <stdbool.h>
#include <stdint.h>

// Capability bits, matching the strings in PROTOCOL.md. The board hides any
// widget whose capability the companion didn't announce in `hello`.
enum {
    CAP_STATS_CPU  = 1 << 0,
    CAP_STATS_RAM  = 1 << 1,
    CAP_STATS_GPU  = 1 << 2,
    CAP_STATS_DISK = 1 << 3,
    CAP_STATS_NET  = 1 << 4,
    CAP_MEDIA      = 1 << 5,
    CAP_SHORTCUTS  = 1 << 6,
    CAP_CLAUDE     = 1 << 7,
    CAP_TRANSIT    = 1 << 8,
    CAP_GITHUB     = 1 << 9,
    CAP_LIGHTS     = 1 << 10,
    CAP_COUNTDOWNS = 1 << 11,
    CAP_UPTIME     = 1 << 12,
    CAP_LYRICS     = 1 << 13,  // `media.lyrics`: synced lyrics on the Music page (opt-in on the computer)
    CAP_DISPLAY    = 1 << 14,  // `display`: whether the computer's monitor is on
    CAP_INTERNET   = 1 << 15,  // `internet`: the computer's connection, on the System page
};

typedef struct {
    float cpu_load;        // 0-100, <0 = unknown
    float cpu_temp;        // deg C, <0 = unknown
    float ram_pct;         // 0-100, <0 = unknown
    int ram_used_mb, ram_total_mb;    // used < 0 = unknown, total <= 0 = unknown
    float gpu_load;        // 0-100, <0 = unknown
    float gpu_temp;        // deg C, <0 = unknown
    int vram_used_mb, vram_total_mb;  // the same
    float net_down_kbps, net_up_kbps;
    float disk_used_gb, disk_total_gb;  // the same
} ui_stats_t;

// What a player can repeat (`repeat` in PROTOCOL.md); -1 = it doesn't offer it.
enum { UI_REPEAT_OFF, UI_REPEAT_ALL, UI_REPEAT_ONE, UI_REPEAT_COUNT };

typedef struct {
    bool playing;
    const char *title, *artist;  // NULL or "" = nothing playing
    int position_s, duration_s;  // <=0 duration = unknown, progress bar hidden
    bool has_accent;             // false = companion sent no accent colour
    uint32_t accent;             // 0xRRGGBB dominant artwork colour (optional `accent` field)
    bool can_seek;               // the player accepts `seek:<s>` (optional field; absent = false)
    bool can_volume;             // the computer accepts `volume:<0-100>` (absent = false)
    int volume;                  // system output volume 0-100; -1 = unknown
    int8_t shuffle;              // 1 on, 0 off; -1 = this player doesn't offer it (no button)
    int8_t repeat;               // UI_REPEAT_*; -1 = this player doesn't offer it (no button)
} ui_media_t;

// Synced lyrics (`lyrics` message): the line being sung and the one after it.
typedef struct {
    const char *line, *next;  // NULL or "" = none
} ui_lyrics_t;

// Weather from Open-Meteo, fetched by the board (weather.c). Temperatures in deg C.
#define UI_WX_NONE  (-1000.0f)  // a temperature the forecast left out
#define UI_WX_HOURS 8           // every 3 hours over the next day, from this hour
#define UI_WX_DAYS  7           // from today

typedef struct {
    int date;         // local date as yyyymmdd; 0 = unknown
    int8_t hour;      // local hour 0-23
    int8_t rain_pct;  // chance of precipitation 0-100, -1 = unknown
    bool is_day;
    int code;         // WMO weather code; -1 when unknown
    float temp;
} ui_weather_hour_t;

typedef struct {
    int date;         // local date as yyyymmdd; 0 = unknown
    int8_t wday;      // 0 = Sunday ... 6; -1 = unknown
    int8_t rain_pct;  // the day's highest chance of precipitation, -1 = unknown
    int code;
    float high, low;
    float uv;         // the day's maximum UV index, < 0 = unknown
    float rain_mm;    // the day's total precipitation, < 0 = unknown
    int sunrise, sunset;  // local minutes after midnight, -1 = unknown
} ui_weather_day_t;

typedef struct {
    bool valid;
    float temp, high, low;  // deg C; NAN for a missing maximum or minimum
    int code;               // WMO weather code; -1 when unknown
    bool is_day;
    // Details; each may be missing from the forecast.
    float feels;            // apparent temperature, UI_WX_NONE = unknown
    int humidity;           // relative humidity %, -1 = unknown
    float wind_kmh;         // < 0 = unknown
    int wind_dir;           // degrees the wind comes from (0 = north), -1 = unknown
    float uv;               // today's maximum UV index, < 0 = unknown
    float rain_mm;          // today's total precipitation, < 0 = unknown
    int rain_pct;           // today's highest chance of precipitation, -1 = unknown
    // Local times in minutes after midnight, -1 = unknown.
    int sunrise, sunset, sunrise_next;  // today's, and tomorrow's sunrise
    int updated;                        // when the reading was taken
    int date;                           // the local date of today's entry (the first day), yyyymmdd; 0 = unknown
    int n_hours, n_days;
    ui_weather_hour_t hours[UI_WX_HOURS];
    ui_weather_day_t days[UI_WX_DAYS];
} ui_weather_t;

// Transit: metro line status and next departures. See `transit` in PROTOCOL.md.
#define UI_TRANSIT_LINES 4
#define UI_TRANSIT_DEPS  6
enum { UI_LINE_UNKNOWN, UI_LINE_NORMAL, UI_LINE_ALERT };

typedef struct {
    char id[4];       // "1", "2", "4" or "5"
    int status;       // UI_LINE_*
    char text[256];   // what is wrong, when status is UI_LINE_ALERT
} ui_transit_line_t;

typedef struct {
    char route[8];
    char label[40];
    int minutes[3];   // soonest first
    int n_minutes;
} ui_transit_dep_t;

typedef struct {
    ui_transit_line_t lines[UI_TRANSIT_LINES];
    int n_lines;
    ui_transit_dep_t deps[UI_TRANSIT_DEPS];
    int n_deps;
    int age_s;        // how old the reading was when it was sent (`age_s`; 0 when it didn't say)
} ui_transit_t;

// GitHub: contribution chart, open work, CI. See `github` in PROTOCOL.md.
#define UI_GH_WEEKS 20
#define UI_GH_REPOS 4
enum { UI_CI_UNKNOWN, UI_CI_SUCCESS, UI_CI_FAILURE, UI_CI_RUNNING };

// Review state of a pull request (`review` in PROTOCOL.md).
enum { UI_REV_NONE, UI_REV_APPROVED, UI_REV_CHANGES, UI_REV_REVIEW, UI_REV_DRAFT };

#define UI_GH_TILES   6   // repositories (tiles) on the overview
#define UI_GH_PRS     3   // pull requests listed per repository
#define UI_GH_ID_LEN  8   // a repository's id
#define UI_GH_PR_ID   16  // a pull request's id ("r0:41")

typedef struct {
    char id[UI_GH_PR_ID];  // named back to the companion: action github / "pr:<id>"
    int number;            // -1 unknown
    char title[48];
    int ci;                // UI_CI_*
    int review;            // UI_REV_*
    int age_s;             // -1 unknown
} ui_gh_pr_t;

// One listed repository. Counts and ages are -1 when the companion could not read them.
typedef struct {
    char id[UI_GH_ID_LEN];
    char name[32];
    int ci_main, ci_branch;  // UI_CI_*
    char branch_name[24];
    int ci_age_s;            // how long ago the newest run started
    int prs_need_you, issues_for_you;
    ui_gh_pr_t prs[UI_GH_PRS];
    int n_prs;
    bool triage;             // the repository has the triage labels: show those counts
    int open, assigned, needs_triage, ready_for_agent, ready_for_human, needs_info;
    char release[16];        // "" unknown
    int last_commit_age_s;
    bool has_firmware;       // this is the repository that publishes the board's firmware
    char fw_latest[16], fw_board[16];  // fw_board "" = the board's own version
} ui_gh_repo_t;

typedef struct {
    char user[40];
    int total, streak;
    uint8_t level[UI_GH_WEEKS][7];  // 0-4: how dark each day's square is
    uint8_t days[UI_GH_WEEKS];      // days filled in each week (the current week is short)
    int n_weeks;
    int prs, reviews, issues;       // -1 = unknown
    struct {
        char repo[32];
        int status;                 // UI_CI_*
    } ci[UI_GH_REPOS];
    int n_ci;
    ui_gh_repo_t repos[UI_GH_TILES];
    int n_repos;                    // 0: an older companion (or none listed): the page draws the chart view
    int actions_used, actions_included;  // GitHub Actions minutes this month; -1 unknown
} ui_github_t;

// Lights. See `lights` in PROTOCOL.md.
#define UI_MAX_LIGHTS 6
#define UI_GROUP_MAX  8  // members in a group

// Why a light's state is unknown (on == -1), when the companion says.
enum { UI_LINK_OK, UI_LINK_SEARCHING, UI_LINK_UNREACHABLE };

// A light's own scenes (Govee's, through the companion), named back as "<light id>:scene:<id>".
#define UI_LIGHT_SCENES 8

typedef struct {
    char id[8];      // the companion's short id ("s3"): ASCII letters, digits, '-' and '_'
    char name[24];
} ui_light_scene_t;

typedef struct {
    char id[24];
    char name[32];
    bool scene;      // a button that runs something; no on/off state
    int on;          // 1, 0, or -1 when unknown
    int brightness;  // 1-100, or -1 when the light can't be dimmed from here
    int link;        // UI_LINK_*: OK unless the companion is looking for the light or can't reach it
    bool can_on_off; // takes "on" / "off" actions as well as "toggle" (`can_on_off` in PROTOCOL.md)
    bool can_color;  // takes "rgb:RRGGBB" and "ct:<kelvin>" (`can_color` in PROTOCOL.md)
    int32_t color;   // the colour it shows, 0xRRGGBB; -1 when unknown or showing white
    int kelvin;      // the white it shows, 2000-9000 K; -1 when unknown or showing a colour
    ui_light_scene_t scenes[UI_LIGHT_SCENES];
    int n_scenes;
    bool bluetooth;  // reached through the computer's Bluetooth (`via` in PROTOCOL.md): different hints
    // A group (`group` in PROTOCOL.md): an entry the companion switches as one. group_count is 0
    // for a plain light, else 1-8 members; group_on of them are on, group_missing don't answer
    // (group_on + group_missing <= group_count).
    uint8_t group_count, group_on, group_missing;
} ui_light_t;

// Every entry the companion knows, shown or hidden (`all` in PROTOCOL.md). RAM only, never NVS.
#define UI_MAX_LIGHT_ENTRIES 16
typedef struct {
    char id[24];
    char name[32];
    bool hidden;  // not on the board's Lights page
    bool group;
} ui_light_entry_t;

// Agenda: days until events, and whether websites are up.
#define UI_MAX_COUNTDOWNS 6
#define UI_MAX_SITES      6

typedef struct {
    char title[64];
    int days;        // 0 = today; < 0 = unknown (the computer sent none)
    int month, day;  // 1-12, 1-31
    int year;        // from `date`; 0 = none (after month and day: positional initialisers keep their meaning)
} ui_countdown_t;

enum { UI_SITE_UP, UI_SITE_DOWN, UI_SITE_ERROR };  // error: the check itself failed (DNS, timeout)

typedef struct {
    char name[32];
    bool up;
    int state;       // UI_SITE_*; from `state`, or from `up` for companions that don't send it
    int ms;          // how long it took to answer
} ui_site_t;

// The computer's internet connection. See `internet` in PROTOCOL.md. Every number is -1 when unknown.
#define UI_NET_SAMPLES 60
enum { UI_NET_TEST_NONE, UI_NET_TEST_RUNNING, UI_NET_TEST_FAILED };

typedef struct {
    int8_t online;          // 1, 0, or -1 when unknown
    int latency_ms;         // rounded
    float jitter_ms;
    float loss_pct;         // of the samples in `hist`
    int16_t hist[UI_NET_SAMPLES];  // connect times in ms, oldest first; -1 = that one got no answer
    int n_hist;
    int since_s;            // how long it has been as `online` says, when sent
    bool has_drop;          // it dropped at least once since the companion started counting
    int drop_ago_s, drop_for_s;
    float today_mb, month_mb;  // what the computer moved, both ways, its own network included
    bool has_speed;         // the last speed test that finished
    float down_mbps, up_mbps;
    float ping_ms;
    int speed_age_s;        // when sent
    int test;               // UI_NET_TEST_*
} ui_internet_t;

// The computer's microphone (`mic` in PROTOCOL.md), for the keys that mute it.
enum { UI_MIC_UNKNOWN, UI_MIC_LIVE, UI_MIC_MUTED };

// AI agents (Claude Code, omp, ...): plan usage and what each session is doing. See `claude` in
// PROTOCOL.md (the message keeps its first name).
#define UI_CLAUDE_SESSIONS 4
// QUESTION: Claude asked something (AskUserQuestion, an MCP prompt); waits on the user like
// PERMISSION. Appended last so the older values keep their numbers.
enum { UI_CLAUDE_WORKING, UI_CLAUDE_PERMISSION, UI_CLAUDE_INPUT, UI_CLAUDE_DONE, UI_CLAUDE_QUESTION,
       UI_CLAUDE_STATE_COUNT };

typedef struct {
    bool known;       // false: the companion didn't send this window (never shown as 0 %)
    int pct;          // 0-100
    int resets_in_s;  // seconds until the window resets; -1 = unknown
    int eta_s;        // pace: seconds until 100 % at the current rate, before the reset; -1 = none sent
    bool lasts;       // pace: at the current rate it will not run out before the reset
} ui_claude_window_t;

typedef struct {
    char id[9];        // first 8 hex characters of the session id; named back in show:<id>, "" if cut
    char project[32];  // "" = unknown
    char agent[16];    // which AI tool ("Claude Code", "omp"); "" = not sent (older companion)
    int state;         // UI_CLAUDE_*
    char detail[24];   // the tool name, for UI_CLAUDE_PERMISSION; may be ""
    int age_s;         // seconds in this state when sent; -1 = unknown
    bool can_show;     // the companion can bring this session's terminal to the front ("Show")
} ui_claude_session_t;

// Token totals (Claude Code's transcripts, counted by the companion): the last 7 days and the top
// models. Counts only. Unknown (`tokens_known` false) hides the widget; it is never drawn as 0.
#define UI_CLAUDE_DAYS   7
#define UI_CLAUDE_MODELS 3
typedef struct {
    char name[16];
    int64_t tokens;
} ui_claude_model_t;

typedef struct {
    ui_claude_window_t five_hour, seven_day;
    ui_claude_window_t model_week;  // a weekly limit on one model (`seven_day_model`); often unknown
    char model_label[16];           // that model's name ("Fable"); "" when model_week is unknown
    bool usage_known;  // at least one window is known
    int age_s;         // how old the usage reading was when sent; -1 = unknown
    ui_claude_session_t sessions[UI_CLAUDE_SESSIONS];
    int n_sessions;    // most urgent first, as the companion sends them
    bool tokens_known;
    int64_t token_days[UI_CLAUDE_DAYS];  // oldest first, the last is today
    ui_claude_model_t models[UI_CLAUDE_MODELS];
    int n_models;
} ui_claude_t;

// The companion's answer to an `action` the board sent. See `action_result` in PROTOCOL.md.
enum { UI_ACT_SHORTCUT, UI_ACT_LIGHT, UI_ACT_MEDIA, UI_ACT_AGENT, UI_ACT_GITHUB, UI_ACT_INTERNET };
#define UI_ACT_ID_LEN    48
#define UI_ACT_ERROR_LEN 41  // 40 bytes and the final 0

typedef struct {
    int kind;                    // UI_ACT_*
    char id[UI_ACT_ID_LEN];      // the action id the board sent ("vscode", "seek:73")
    bool ok;                     // shortcuts: started (not "finished"); media: the player took it
    char error[UI_ACT_ERROR_LEN];  // short reason when !ok; may be ""
} ui_action_result_t;

#define UI_MAX_SHORTCUTS 6
#define UI_ID_LEN 24
#define UI_LABEL_LEN 24

typedef struct {
    char id[UI_ID_LEN];
    char label[UI_LABEL_LEN];
    bool shows_mic;  // the key mutes the microphone: it is marked while that is muted (`shows`)
} ui_shortcut_t;
