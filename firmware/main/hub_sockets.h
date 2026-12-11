// The web server's socket table: which listener owns each open socket, its connection
// generation and its receive deadline. Pure: no ESP-IDF, no lock, no clock, so the rules that
// keep a shutdown off a recycled fd have host tests (tests/test_sockets.c).
//
// hub_server.c holds one table behind a mutex and does the real shutdown(); every call here
// must be made with that mutex held, and a shutdown decided here must happen before it is
// released (a close removes the entry under the same mutex, so the fd cannot be reused between).
//
// A socket is the pair (fd, owner): the owner is the listener (an httpd handle), never NULL.
// Each registration gets a new generation, never 0, so a send or a close queued for an earlier
// connection on the same fd number is told apart from the current one.
#pragma once

#include <stdbool.h>
#include <stddef.h>
#include <stdint.h>

#define HUB_SOCKETS_MAX 16

typedef struct {
    int fd;
    void *owner;           // NULL: the slot is free
    uint64_t conn_gen;
    int64_t deadline_us;   // absolute; 0 = none
} hub_socket_t;

typedef struct {
    hub_socket_t s[HUB_SOCKETS_MAX];
    uint64_t seq;          // the last generation handed out
} hub_sockets_t;

// Registers a newly opened socket. Its generation, or 0 when the table is full (or owner is NULL).
uint64_t hub_sockets_add(hub_sockets_t *t, int fd, void *owner);
// Forgets a closed socket. False when it was never registered (a failed TLS handshake, a
// rejected open): then nothing here is its, and the caller must not treat it as one of its own.
bool hub_sockets_forget(hub_sockets_t *t, int fd, void *owner);
// The socket with this fd, whichever listener owns it; all zero (owner NULL) when there is none.
hub_socket_t hub_sockets_find(const hub_sockets_t *t, int fd);
// Sets the socket's absolute receive deadline (0 clears it). Unknown fd: nothing.
void hub_sockets_set_deadline(hub_sockets_t *t, int fd, int64_t deadline_us);
// True when (fd, owner) is still the connection of generation `conn_gen`: only then may it be
// shut down. A stale generation, generation 0, another owner or a closed fd: false.
bool hub_sockets_may_shut(const hub_sockets_t *t, int fd, void *owner, uint64_t conn_gen);
// Calls shut(fd) for every socket whose deadline has passed at `now_us`. Deadlines are kept,
// so a socket that hasn't closed yet is named again next time.
void hub_sockets_expire(const hub_sockets_t *t, int64_t now_us, void (*shut)(int fd));
