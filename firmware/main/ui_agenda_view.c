// The Agenda view (see ui_agenda_view.h). No LVGL.
#include "ui_agenda_view.h"

#include <stdio.h>
#include <string.h>
#include <time.h>

#include "ui_text.h"

#define DASH "\xE2\x80\x94"  // UI_DASH

static const char *mon_short(int m)
{
    static const char *const EN[12] = {"JAN", "FEB", "MAR", "APR", "MAY", "JUN", "JUL", "AUG", "SEP", "OCT", "NOV", "DEC"};
    if (m < 1 || m > 12) return "";
    return EN[m - 1];
}

void ui_agenda_event(const ui_countdown_t *e, const struct tm *now, ui_agenda_event_t *v)
{
    memset(v, 0, sizeof(*v));
    int days = ui_countdown_days(e, now);  // < 0: unknown
    v->days = days;
    bool today = days == 0, tomorrow = days == 1;
    // Today: red; tomorrow: amber; this week: normal; later: quieter.
    v->hi = today ? UI_AG_TONE_HOT : tomorrow ? UI_AG_TONE_WARN : 0;
    v->mon = mon_short(e->month);
    v->day_known = e->day > 0 && e->day <= 31;  // else sent without a date (or with one that isn't)
    if (v->day_known) snprintf(v->day, sizeof(v->day), "%d", e->day);
    else snprintf(v->day, sizeof(v->day), DASH);

    // The weekday of the leaf's date (before the clock is set the date is 1970: say how far off
    // it is instead of naming a wrong day).
    int wday = ui_clock_of(now).set ? ui_date_wday(now, e->month, e->day) : -1;
    if (today) snprintf(v->when, sizeof(v->when), "%s", "Today");
    else if (tomorrow) snprintf(v->when, sizeof(v->when), "%s", "Tomorrow");
    else if (wday >= 0) snprintf(v->when, sizeof(v->when), "%s", ui_weekday(wday));
    else if (days > 0) snprintf(v->when, sizeof(v->when), "In %d days", days);
    else snprintf(v->when, sizeof(v->when), "%s", DASH);
    v->when_tone = v->hi ? v->hi : wday < 0 && days < 0 ? UI_AG_TONE_TEXT3 : UI_AG_TONE_TEXT2;
    v->when_big = v->hi != 0;

    // Days left on the right; not for today or tomorrow (the row already says it).
    v->num_shown = !today && !tomorrow;
    v->unit_shown = v->num_shown && days >= 0;
    v->num_known = days >= 0;
    if (v->num_known) snprintf(v->num, sizeof(v->num), "%d", days);
    v->num_tone = days <= 7 ? UI_AG_TONE_TEXT : UI_AG_TONE_TEXT2;
    v->unit = days == 1 ? "day" : "days";
}

void ui_agenda_site(const ui_site_t *s, ui_agenda_site_t *v)
{
    memset(v, 0, sizeof(*v));
    bool up = s->state == UI_SITE_UP, down = s->state == UI_SITE_DOWN;
    // A failed check (DNS or a timeout on the computer's side) is not "down": no alarm.
    bool unknown = s->state == UI_SITE_ERROR, slow = up && s->ms >= UI_AGENDA_SLOW_MS;
    v->dot = up ? (slow ? UI_AG_TONE_WARN : UI_AG_TONE_OK) : down ? UI_AG_TONE_HOT : UI_AG_TONE_WARN;
    v->down = down;
    v->ms_shown = !down;
    if (up && s->ms > 0) snprintf(v->ms, sizeof(v->ms), "%d ms", s->ms);
    else snprintf(v->ms, sizeof(v->ms), DASH);
    v->ms_tone = slow ? UI_AG_TONE_WARN : unknown ? UI_AG_TONE_TEXT3 : UI_AG_TONE_TEXT2;
    v->detail = down ? "Not answering" : unknown ? "Check failed" : slow ? "Up · slow" : "Up";
    v->detail_tone = down ? UI_AG_TONE_HOT : slow || unknown ? UI_AG_TONE_WARN : UI_AG_TONE_TEXT2;
}

void ui_agenda_sites_chip(const ui_sites_t *s, int n_sites, char *buf, int n, uint8_t *dot, uint8_t *text)
{
    // Everything fine, how many are down, or how many couldn't be checked.
    if (s->down) snprintf(buf, n, "%d down", s->down);
    else if (s->failed) snprintf(buf, n, "%d not checked", s->failed);
    else if (n_sites == 1) snprintf(buf, n, "%s", "Up");
    else snprintf(buf, n, "All %d up", n_sites);
    *dot = s->down ? UI_AG_TONE_HOT : s->failed ? UI_AG_TONE_WARN : UI_AG_TONE_OK;
    *text = s->down ? UI_AG_TONE_HOT : s->failed ? UI_AG_TONE_WARN : UI_AG_TONE_TEXT2;
}

void ui_agenda_tile(const ui_model_t *m, const ui_countdown_t *next, const struct tm *now, const ui_sites_t *sites,
                    ui_agenda_tile_t *v)
{
    memset(v, 0, sizeof(*v));
    if (next) {
        int days = ui_countdown_days(next, now);
        v->caption = "Up next";
        snprintf(v->title, sizeof(v->title), "%s", next->title);
        v->today = days == 0;
        v->known = days >= 0;
        if (v->today) {
            v->num_tone = UI_AG_TONE_HOT;
        } else if (v->known) {
            snprintf(v->num, sizeof(v->num), "%d", days);
            v->unit = days == 1 ? "day" : "days";
            v->num_tone = days <= 3 ? UI_AG_TONE_AGENDA : UI_AG_TONE_FG;
        }
        return;
    }
    // Only websites: how many answer. No check worked: nobody knows, which is not "0 up".
    v->caption = "Websites";
    v->known = sites->down || sites->up;
    if (v->known) {
        snprintf(v->num, sizeof(v->num), "%d", sites->down ? sites->down : sites->up);
        v->unit = sites->down ? "down" : "up";
        v->num_tone = sites->down ? UI_AG_TONE_HOT : UI_AG_TONE_FG;
    }
    // A failed check is not "down" and not "answering" either.
    if (sites->down) snprintf(v->title, sizeof(v->title), "%s", m->sites[sites->first_down].name);
    else if (sites->failed) snprintf(v->title, sizeof(v->title), "%d not checked", sites->failed);
    else snprintf(v->title, sizeof(v->title), "%s", "All answering");
}

void ui_agenda_line(const ui_countdown_t *next, const struct tm *now, const ui_sites_t *sites, char *buf, int n)
{
    buf[0] = 0;
    if (sites->down) {
        snprintf(buf, n, "%d down", sites->down);
        return;
    }
    int days = next ? ui_countdown_days(next, now) : -1;
    if (days >= 0) ui_countdown_words(days, buf, n);
}
