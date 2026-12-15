// One value in the board's flash storage (the NVS namespace "bureau"), written whole.
#pragma once

#include <stdbool.h>
#include <stddef.h>

// False when it could not be saved, which is logged naming `what` ("the shopping list"), never
// the data. Flash may then hold either the old value or this one.
bool nvs_blob_save(const char *key, const void *data, size_t len, const char *what);
