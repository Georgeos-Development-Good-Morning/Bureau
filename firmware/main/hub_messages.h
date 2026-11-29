// The messages a signed-in companion sends, one row per type (hub_messages.c): `stats`,
// `media`, `config`, ... See PROTOCOL.md. `hello` and `pair` are not here: they are the
// sign-in (hub_session.c).
//
// No ESP-IDF in here, so the host tests can send a message through the same path as the
// board (firmware/tests/test_model.c).
#pragma once

#include <stdbool.h>

struct cJSON;

// Applies one message: parses `data` with its hub_parse_*(), then stores the result in the
// UI (ui_set_*) with the display lock held. False when `type` is not one of the rows; such
// a message is ignored on purpose (forward compatibility), and so is one its parser rejects.
// Web server task only: messages are handled one at a time and share one parse buffer.
bool hub_message_apply(const char *type, const struct cJSON *data);
