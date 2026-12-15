#pragma once
#include "FreeRTOS.h"

typedef void (*TaskFunction_t)(void *);
typedef struct test_task *TaskHandle_t;
BaseType_t xTaskCreate(TaskFunction_t fn, const char *name, uint32_t stack, void *arg, int prio, TaskHandle_t *out);
uint32_t ulTaskNotifyTake(BaseType_t clear, TickType_t wait);
void xTaskNotifyGive(TaskHandle_t t);
void vTaskDelay(TickType_t ticks);
