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
