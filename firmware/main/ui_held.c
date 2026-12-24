// What a finger went down on, by its id. See ui_held.h.
#include "ui_held.h"

#include <stdio.h>
#include <string.h>

static uint32_t s_session;

void ui_held_new_session(void) { ++s_session; }

void ui_hold(ui_held_t *h, const char *id)
{
    h->session = s_session;
    snprintf(h->id, sizeof(h->id), "%s", id ? id : "");
}

int ui_held_find(const ui_held_t *h, const void *items, size_t size, size_t id_at, int n)
{
    if (h->session != s_session || n <= 0) return -1;
    const char *at = (const char *)items + id_at;
    for (int i = 0; h->id[0] && i < n; i++) {
        if (strcmp(at + (size_t)i * size, h->id) == 0) return i;
    }
    return -1;
}
