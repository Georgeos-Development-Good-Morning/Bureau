// Adapted from Desk Hub (https://github.com/zacharyinserra/deskhub), MIT License,
// Copyright (c) 2026 Desk Hub contributors. See THIRD_PARTY_NOTICES.md.
#pragma once

#include <stdbool.h>

// Connects to Wi-Fi, starts SNTP and advertises <hostname>.local over mDNS.
void net_start(void);
bool net_connected(void);
bool net_time_valid(void);
const char *net_ip(void);
