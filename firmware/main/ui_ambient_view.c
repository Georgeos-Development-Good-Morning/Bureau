// The ambient view (see ui_ambient_view.h): Standby's words and numbers, without LVGL.
#include "ui_ambient_view.h"

#include <stdio.h>
#include <string.h>

#include "ui_text.h"

#define DASH "\xE2\x80\x94"  // UI_DASH

// ---- the clock -------------------------------------------------------------------------------
void ui_ambient_date(const ui_ambient_in_t *in, const struct tm *tm, const char *focus, char *line1, int n1,
                     char *line2, int n2)
{
    line2[0] = 0;
    if (tm->tm_year < 120) {
        snprintf(line1, n1, "%s", "Setting the clock...");
        return;
    }
    if (in->morning && in->analog) {
        // Beside the dial: the greeting, then the whole date.
        snprintf(line1, n1, "%s", focus[0] ? focus : "Good morning");
        snprintf(line2, n2, "%s, %s %d", ui_weekday(tm->tm_wday), ui_month(tm->tm_mon), tm->tm_mday);
        return;
    }
    if (in->analog) {
        // Two lines beside the dial: the weekday (or the focus session), then the date.
        snprintf(line1, n1, "%s", focus[0] ? focus : ui_weekday(tm->tm_wday));
        snprintf(line2, n2, "%s %d", ui_month(tm->tm_mon), tm->tm_mday);
        return;
    }
    char hi[48];
    if (focus[0]) snprintf(hi, sizeof(hi), "%s · ", focus);
    else snprintf(hi, sizeof(hi), "%s", in->morning ? "Good morning · " : "");
    snprintf(line1, n1, "%s%s, %s %d", hi, ui_weekday(tm->tm_wday), ui_month(tm->tm_mon), tm->tm_mday);
}

void ui_ambient_hands(const struct tm *tm, int *hour, int *minute, int *second)
{
    *hour = (tm->tm_hour % 12) * 30 + tm->tm_min / 2;
    *minute = tm->tm_min * 6;
    *second = tm->tm_sec * 6;
}

// ---- complications ---------------------------------------------------------------------------
static bool comp_wanted(const ui_ambient_in_t *in, int i)
{
    const ui_model_t *m = in->m;
    switch (i) {
    case UI_AMB_C_WEATHER: return m->weather.valid && m->set.on[SET_HOME_WEATHER];
    case UI_AMB_C_AGENDA: return in->agenda && m->n_countdowns > 0;
    case UI_AMB_C_MUSIC: return m->media.has_track && m->media.playing;
    default: return false;
    }
}

// The weather's kind and icon key: -1 / 99 when the forecast left the conditions out.
static void wx_of(const ui_weather_t *w, int *kind, int *key)
{
    bool known = w->code >= 0;
    *kind = known ? ui_wx_kind(w->code) : -1;
    *key = known ? *kind * 2 + w->is_day : 99;
}

void ui_ambient_comp(const ui_ambient_in_t *in, int i, bool summary, ui_ambient_comp_t *c)
{
    memset(c, 0, sizeof(*c));
    c->wx_kind = -1;
    c->wx_key = 99;
    c->line2_tone = UI_AMB_TONE_FG2;
    c->shown = comp_wanted(in, i) && !summary;
    if (!c->shown) return;
    const ui_model_t *m = in->m;
    if (i == UI_AMB_C_WEATHER) {
        const ui_weather_t *w = &m->weather;
        wx_of(w, &c->wx_kind, &c->wx_key);
        c->wx_day = w->is_day;
        snprintf(c->line1, sizeof(c->line1), "%d°", ui_degrees(w->temp));
        snprintf(c->line2, sizeof(c->line2), "%s", c->wx_kind >= 0 ? ui_wx_text(c->wx_kind) : DASH);
    } else if (i == UI_AMB_C_AGENDA) {
        const ui_countdown_t *e = in->next;
        snprintf(c->line1, sizeof(c->line1), "%s", e->title);
        if (e->days < 0) snprintf(c->line2, sizeof(c->line2), "%s", DASH);  // unknown
        else if (e->days == 0) snprintf(c->line2, sizeof(c->line2), "%s", "Today");
        else if (e->days == 1) snprintf(c->line2, sizeof(c->line2), "%s", "Tomorrow");
        else snprintf(c->line2, sizeof(c->line2), "In %d days", e->days);
        c->line2_tone = e->days == 0 && !in->night ? UI_AMB_TONE_HOT : UI_AMB_TONE_FG2;
    } else {
        snprintf(c->line1, sizeof(c->line1), "%s", m->media.title);
        snprintf(c->line2, sizeof(c->line2), "%s", m->media.artist);
        c->art = !in->night && in->art;
    }
}

void ui_ambient_comp_row(const int natural[], int n, int screen_w, int x[], int w[])
{
    const int gap = UI_AMB_COMP_GAP, room = screen_w - 2 * 48;
    int total = 0, nat[UI_AMB_C_COUNT];
    for (int k = 0; k < n && k < UI_AMB_C_COUNT; k++) {
        nat[k] = natural[k] > 320 ? 320 : natural[k];
        total += nat[k];
    }
    int avail = room - (n - 1) * gap;
    int at = (screen_w - (total < avail ? total : avail) - (n - 1) * gap) / 2;
    for (int k = 0; k < n && k < UI_AMB_C_COUNT; k++) {
        w[k] = total <= avail ? nat[k] : nat[k] * avail / total;
        x[k] = at;
        at += w[k] + gap;
    }
}

int ui_ambient_column_top(int n, int screen_h) { return (screen_h - (118 + n * 92 - 20)) / 2; }

// ---- the morning summary -----------------------------------------------------------------------
static const ui_transit_dep_t *bus_next(const ui_ambient_in_t *in)
{
    const ui_model_t *m = in->m;
    if (!m->online || !in->transit || !m->set.on[SET_TRANSIT_BUSES]) return NULL;
    const ui_transit_dep_t *best = NULL;
    for (int i = 0; i < m->transit.n_deps; i++) {
        const ui_transit_dep_t *d = &m->transit.deps[i];
        if (d->n_minutes && (!best || d->minutes[0] < best->minutes[0])) best = d;
    }
    return best;
}

// Today's and tomorrow's events, soonest first (at most UI_AMB_M_ROWS); returns how many. An
// event whose days are unknown is neither.
static int agenda_soon(const ui_ambient_in_t *in, const ui_countdown_t *out[UI_AMB_M_ROWS])
{
    const ui_model_t *m = in->m;
    int n = 0;
    if (!in->agenda) return 0;
    for (int day = 0; day <= 1; day++) {
        for (int i = 0; i < m->n_countdowns && n < UI_AMB_M_ROWS; i++) {
            if (m->countdowns[i].days == day) out[n++] = &m->countdowns[i];
        }
    }
    return n;
}

static int shop_left(const ui_ambient_in_t *in)
{
    if (!in->shopping) return 0;
    int left = 0;
    for (int i = 0; i < in->shop_count; i++) left += !in->shop_item(i)->done;
    return left;
}

void ui_ambient_card(const ui_ambient_in_t *in, int i, ui_ambient_card_t *c)
{
    const ui_model_t *m = in->m;
    memset(c, 0, sizeof(*c));
    c->wx_kind = -1;
    c->wx_key = 99;
    // The tones each text is made with; a card changes only those it says.
    c->cap_tone = UI_AMB_TONE_FG2;
    c->main_tone = UI_AMB_TONE_FG;
    c->sub_tone = in->analog ? UI_AMB_TONE_FG2 : UI_AMB_TONE_FG;
    c->sub2_tone = UI_AMB_TONE_FG2;
    switch (i) {
    case UI_AMB_M_WEATHER: {
        const ui_weather_t *w = &m->weather;
        if (!w->valid || !m->set.on[SET_HOME_WEATHER]) return;
        wx_of(w, &c->wx_kind, &c->wx_key);
        c->wx_day = w->is_day;
        const char *cond = c->wx_kind >= 0 ? ui_wx_text(c->wx_kind) : DASH;
        snprintf(c->cap, sizeof(c->cap), "%s", "WEATHER");
        char high[16], low[16];
        ui_wx_temperature(high, sizeof(high), w->high);
        ui_wx_temperature(low, sizeof(low), w->low);
        if (in->analog) {
            snprintf(c->main, sizeof(c->main), "%d° · %s", ui_degrees(w->temp), cond);
            snprintf(c->sub, sizeof(c->sub), "High %s · Low %s", high, low);
        } else {
            snprintf(c->main, sizeof(c->main), "%d°", ui_degrees(w->temp));
            snprintf(c->sub, sizeof(c->sub), "%s", cond);
            snprintf(c->sub2, sizeof(c->sub2), "High %s · Low %s", high, low);
        }
        c->on = true;
        return;
    }
    case UI_AMB_M_AGENDA: {
        const ui_countdown_t *e[UI_AMB_M_ROWS];
        int n = agenda_soon(in, e);
        if (!n) return;
        // Digital: the day is the heading, and tomorrow's events get their own heading under
        // today's (the titles keep the card's width). Analog: the day right of each title.
        bool today = e[0]->days == 0;
        snprintf(c->cap, sizeof(c->cap), "%s", today ? "TODAY" : "TOMORROW");
        c->cap_tone = today ? UI_AMB_TONE_HOT : UI_AMB_TONE_FG2;
        c->n_rows = n;
        for (int k = 0; k < n; k++) {
            snprintf(c->row[k].title, sizeof(c->row[k].title), "%s", e[k]->title);
            bool t = e[k]->days == 0;
            bool heading = !in->analog && k > 0 && t != (e[k - 1]->days == 0);
            c->row[k].when_shown = in->analog || heading;
            c->row[k].when_tone = UI_AMB_TONE_FG2;
            if (in->analog) {
                c->row[k].when = t ? "Today" : "Tomorrow";
                c->row[k].when_tone = t ? UI_AMB_TONE_HOT : UI_AMB_TONE_FG2;
            } else if (heading) {
                c->row[k].when = "TOMORROW";
            }
        }
        c->on = true;
        return;
    }
    case UI_AMB_M_BUS: {
        const ui_transit_dep_t *d = bus_next(in);
        if (!d) return;
        int age = in->transit_age_s;
        bool stale = age >= UI_TRANSIT_STALE_S;
        snprintf(c->cap, sizeof(c->cap), "BUS %s", d->route);
        bool now = d->minutes[0] < 1;
        char mins[16], buf[96];
        if (now) snprintf(mins, sizeof(mins), "%s", "Now");
        else snprintf(mins, sizeof(mins), "%d", d->minutes[0]);
        if (in->analog) {
            if (now) snprintf(c->main, sizeof(c->main), "%s · %s", d->route, mins);
            else snprintf(c->main, sizeof(c->main), "%s · %s min", d->route, mins);
        } else {
            snprintf(c->main, sizeof(c->main), "%s", mins);
            snprintf(c->unit, sizeof(c->unit), "%s", now ? "" : "min");
        }
        // Old data: the minutes go grey and the card says how old they are.
        c->main_tone = stale ? UI_AMB_TONE_FG3 : UI_AMB_TONE_FG;
        if (stale) snprintf(buf, sizeof(buf), "%d min old", age / 60);
        else if (d->n_minutes >= 2) snprintf(buf, sizeof(buf), "%s %d min", "then", d->minutes[1]);
        else buf[0] = 0;
        if (in->analog) {
            snprintf(c->sub, sizeof(c->sub), "%s%s%s", d->label, buf[0] ? " · " : "", buf);
        } else {
            snprintf(c->sub, sizeof(c->sub), "%s", d->label);
            snprintf(c->sub2, sizeof(c->sub2), "%s", buf);
            c->sub2_tone = stale ? UI_AMB_TONE_ALERT : UI_AMB_TONE_FG2;
        }
        c->on = true;
        return;
    }
    default: {
        int left = shop_left(in);
        if (!left) return;
        snprintf(c->cap, sizeof(c->cap), "%s", "SHOPPING");
        // A peek at the list: the first things on it.
        char b2[144];
        int len = 0;
        b2[0] = 0;
        for (int k = 0, shown = 0; k < in->shop_count && shown < 3; k++) {
            const shop_item_t *it = in->shop_item(k);
            if (it->done) continue;
            len += snprintf(b2 + len, sizeof(b2) - len, "%s%s", shown ? ", " : "", it->text);
            if (len >= (int)sizeof(b2)) len = sizeof(b2) - 1;
            shown++;
        }
        if (in->analog) {
            snprintf(c->main, sizeof(c->main), "%d to buy", left);
            snprintf(c->sub, sizeof(c->sub), "%s", b2);
        } else {
            snprintf(c->main, sizeof(c->main), "%d", left);
            snprintf(c->sub, sizeof(c->sub), "%s", "to buy");
            c->sub_tone = UI_AMB_TONE_FG2;
            snprintf(c->sub2, sizeof(c->sub2), "%s", b2);
        }
        c->on = true;
        return;
    }
    }
}

void ui_ambient_card_row(const int which[], int n, int screen_w, int x[], int w[])
{
    static const int WEIGHT[UI_AMB_M_COUNT] = {11, 13, 10, 8};
    const int margin = 24, gap = 12;
    int sum = 0;
    for (int k = 0; k < n; k++) sum += WEIGHT[which[k]];
    if (sum <= 0) return;
    int room = screen_w - 2 * margin - (n - 1) * gap, used = 0;
    for (int k = 0; k < n; k++) {
        w[k] = room * WEIGHT[which[k]] / sum;
        if (w[k] > 300) w[k] = 300;
        used += w[k];
    }
    int at = (screen_w - used - (n - 1) * gap) / 2;
    for (int k = 0; k < n; k++) {
        x[k] = at;
        at += w[k] + gap;
    }
}

// ---- the alert line ----------------------------------------------------------------------------
int ui_ambient_alert(bool online, bool agents, bool dnd, int waiting)
{
    return online && agents && !dnd ? waiting : -1;
}
