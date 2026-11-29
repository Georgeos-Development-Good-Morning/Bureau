#pragma once
// The simulator has no web server. sim.c stands in for the session where the UI uses it
// (hub_session_online, hub_session_send_action in main/hub_session.h) and for this.
void hub_server_revalidate(void);
