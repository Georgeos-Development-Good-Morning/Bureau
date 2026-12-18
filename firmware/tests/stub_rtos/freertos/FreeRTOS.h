// Just enough FreeRTOS for a host test to run one task itself (test_shop_store.c): one tick is
// one millisecond of the test's clock.
#pragma once
#include <stdint.h>

typedef uint32_t TickType_t;
typedef int BaseType_t;
#define portMAX_DELAY 0xFFFFFFFFu
#define pdTRUE 1
#define pdPASS 1
#define pdMS_TO_TICKS(ms) ((TickType_t)(ms))
