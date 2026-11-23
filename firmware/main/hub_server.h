#pragma once

#include <stdbool.h>

// WebSocket server at ws://<hostname>.local/ws for the PC companion.
// Implements PROTOCOL.md v1.
void hub_server_start(void);

// True while an authenticated companion has sent something in the last 5 s.
bool hub_server_pc_online(void);

// Send an `action` to the companion (kind: "shortcut" | "media" | "alert"). Safe from any task.
void hub_server_send_action(const char *kind, const char *id);
