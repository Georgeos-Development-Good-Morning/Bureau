// The numbers of a `diag` message and of GET /debug/perf: firmware, uptime, heap, reset reason,
// Wi-Fi signal, LVGL object count and the calling task's stack. ESP-IDF side; the message itself
// is built by hub_diag_fill() (hub_proto.c), the frame timing kept by perf.c.
#pragma once

#include "hub_proto.h"

// Fills `out`. Takes the display lock to count LVGL objects, so never call it with a lock the
// LVGL task may wait on (the web server's session lock); stack_free is the calling task's.
void diag_collect(hub_diag_t *out);
