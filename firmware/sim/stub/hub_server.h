#pragma once
#include <stdbool.h>
bool hub_server_pc_online(void);
void hub_server_send_action(const char *kind, const char *id);
void hub_server_revalidate(void);
