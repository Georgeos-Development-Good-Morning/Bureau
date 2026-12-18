// The web server's socket table. See hub_sockets.h.
#include "hub_sockets.h"

// owner NULL matches any listener.
static const hub_socket_t *find(const hub_sockets_t *t, int fd, const void *owner)
{
    for (size_t i = 0; i < HUB_SOCKETS_MAX; i++) {
        const hub_socket_t *s = &t->s[i];
        if (s->owner && s->fd == fd && (!owner || s->owner == owner)) return s;
    }
    return NULL;
}

uint64_t hub_sockets_add(hub_sockets_t *t, int fd, void *owner)
{
    if (!owner) return 0;
    hub_sockets_handshake_end(t, fd);
    for (size_t i = 0; i < HUB_SOCKETS_MAX; i++) {
        if (t->s[i].owner) continue;
        if (++t->seq == 0) t->seq = 1;   // 0 means "no connection": never hand it out
        t->s[i] = (hub_socket_t){.fd = fd, .owner = owner, .conn_gen = t->seq};
        return t->s[i].conn_gen;
    }
    return 0;
}

bool hub_sockets_forget(hub_sockets_t *t, int fd, void *owner)
{
    if (!owner) return false;
    hub_socket_t *s = (hub_socket_t *)find(t, fd, owner);
    if (!s) return false;
    *s = (hub_socket_t){0};
    return true;
}

hub_socket_t hub_sockets_find(const hub_sockets_t *t, int fd)
{
    const hub_socket_t *s = find(t, fd, NULL);
    return s ? *s : (hub_socket_t){0};
}

void hub_sockets_set_deadline(hub_sockets_t *t, int fd, int64_t deadline_us)
{
    hub_socket_t *s = (hub_socket_t *)find(t, fd, NULL);
    if (s) s->deadline_us = deadline_us;
}

bool hub_sockets_may_shut(const hub_sockets_t *t, int fd, void *owner, uint64_t conn_gen)
{
    if (!owner || !conn_gen) return false;
    const hub_socket_t *s = find(t, fd, owner);
    return s && s->conn_gen == conn_gen;
}

void hub_sockets_expire(const hub_sockets_t *t, int64_t now_us, void (*shut)(int fd))
{
    for (size_t i = 0; i < HUB_SOCKETS_MAX; i++) {
        const hub_socket_t *s = &t->s[i];
        if (s->owner && s->deadline_us && now_us >= s->deadline_us) shut(s->fd);
    }
}

static hub_handshake_t *handshake(hub_sockets_t *t, int fd)
{
    for (size_t i = 0; i < HUB_SOCKETS_MAX; i++) if (t->hs[i].used && t->hs[i].fd == fd) return &t->hs[i];
    return NULL;
}

void hub_sockets_handshake_end(hub_sockets_t *t, int fd)
{
    hub_handshake_t *h = handshake(t, fd);
    if (h) *h = (hub_handshake_t){0};
}

void hub_sockets_handshakes(hub_sockets_t *t, const int *fds, size_t n, int64_t now_us, int64_t limit_us,
                            void (*shut)(int fd))
{
    // Forget the clocks of sockets no longer listed, or registered since.
    for (size_t i = 0; i < HUB_SOCKETS_MAX; i++) {
        hub_handshake_t *h = &t->hs[i];
        if (!h->used) continue;
        bool listed = false;
        for (size_t j = 0; j < n && !listed; j++) listed = fds[j] == h->fd;
        if (!listed || find(t, h->fd, NULL)) *h = (hub_handshake_t){0};
    }
    for (size_t j = 0; j < n; j++) {
        int fd = fds[j];
        if (fd < 0 || find(t, fd, NULL)) continue;
        hub_handshake_t *h = handshake(t, fd);
        if (!h) {
            for (size_t i = 0; i < HUB_SOCKETS_MAX && !h; i++) if (!t->hs[i].used) h = &t->hs[i];
            if (!h) continue;  // more than the table holds: timed once a slot frees
            *h = (hub_handshake_t){.fd = fd, .used = true, .since_us = now_us};
        } else if (now_us - h->since_us >= limit_us) {
            shut(fd);
        }
    }
}
