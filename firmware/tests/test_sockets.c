// The web server's socket table (main/hub_sockets.c): generations that keep a shutdown off a
// recycled fd, receive deadlines, a full table, closes of sockets never registered. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "hub_sockets.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)

// Two listeners, as on the board (HTTP and HTTPS).
static int http_l, tls_l;
#define HTTP ((void *)&http_l)
#define TLS  ((void *)&tls_l)

static int shut_fds[HUB_SOCKETS_MAX + 1];
static size_t shut_n;
static void shut(int fd)
{
    if (shut_n < sizeof(shut_fds) / sizeof(shut_fds[0])) shut_fds[shut_n] = fd;
    shut_n++;
}
static void expire(const hub_sockets_t *t, int64_t now)
{
    shut_n = 0;
    hub_sockets_expire(t, now, shut);
}
static bool was_shut(int fd)
{
    for (size_t i = 0; i < shut_n && i < sizeof(shut_fds) / sizeof(shut_fds[0]); i++) if (shut_fds[i] == fd) return true;
    return false;
}

static void test_add_find(void)
{
    hub_sockets_t t = {0};
    uint64_t a = hub_sockets_add(&t, 54, HTTP);
    uint64_t b = hub_sockets_add(&t, 55, TLS);
    CHECK(a != 0 && b != 0 && a != b);
    hub_socket_t s = hub_sockets_find(&t, 55);
    CHECK(s.owner == TLS && s.fd == 55 && s.conn_gen == b && s.deadline_us == 0);
    CHECK(hub_sockets_find(&t, 54).owner == HTTP);
    hub_socket_t none = hub_sockets_find(&t, 56);
    CHECK(none.owner == NULL && none.conn_gen == 0 && none.deadline_us == 0);
    // A NULL owner would read as a free slot: refused.
    CHECK(hub_sockets_add(&t, 57, NULL) == 0);
    CHECK(hub_sockets_find(&t, 57).owner == NULL);
}

static void test_recycled_fd(void)
{
    hub_sockets_t t = {0};
    uint64_t old = hub_sockets_add(&t, 54, TLS);
    CHECK(hub_sockets_may_shut(&t, 54, TLS, old));
    CHECK(hub_sockets_forget(&t, 54, TLS));
    // Closed: a close queued for it before it went has nothing to hit.
    CHECK(!hub_sockets_may_shut(&t, 54, TLS, old));
    // The number comes back for a new connection, on either listener.
    uint64_t fresh = hub_sockets_add(&t, 54, TLS);
    CHECK(fresh != old && fresh != 0);
    CHECK(!hub_sockets_may_shut(&t, 54, TLS, old));
    CHECK(hub_sockets_may_shut(&t, 54, TLS, fresh));
    CHECK(hub_sockets_forget(&t, 54, TLS));
    uint64_t plain = hub_sockets_add(&t, 54, HTTP);
    CHECK(!hub_sockets_may_shut(&t, 54, TLS, fresh));
    CHECK(!hub_sockets_may_shut(&t, 54, HTTP, fresh));
    CHECK(hub_sockets_may_shut(&t, 54, HTTP, plain));
    // Generation 0 is "no connection" and NULL is no listener: never shut.
    CHECK(!hub_sockets_may_shut(&t, 54, HTTP, 0));
    CHECK(!hub_sockets_may_shut(&t, 54, NULL, plain));
    // Generations keep counting across closes; none is ever 0.
    uint64_t prev = plain;
    for (int i = 0; i < 100; i++) {
        CHECK(hub_sockets_forget(&t, 54, HTTP));
        uint64_t g = hub_sockets_add(&t, 54, HTTP);
        CHECK(g > prev);
        prev = g;
    }
}

static void test_forget_unregistered(void)
{
    hub_sockets_t t = {0};
    // A failed TLS handshake closes an fd that was never registered.
    CHECK(!hub_sockets_forget(&t, 60, TLS));
    uint64_t g = hub_sockets_add(&t, 61, HTTP);
    CHECK(!hub_sockets_forget(&t, 60, TLS));
    // The same number on the other listener is not this socket.
    CHECK(!hub_sockets_forget(&t, 61, TLS));
    CHECK(!hub_sockets_forget(&t, 61, NULL));
    CHECK(hub_sockets_may_shut(&t, 61, HTTP, g));
    CHECK(hub_sockets_forget(&t, 61, HTTP));
    // Closed twice: the second is a stranger.
    CHECK(!hub_sockets_forget(&t, 61, HTTP));
    CHECK(hub_sockets_find(&t, 61).owner == NULL);
}

static void test_deadlines(void)
{
    hub_sockets_t t = {0};
    hub_sockets_add(&t, 50, HTTP);
    hub_sockets_add(&t, 51, TLS);
    hub_sockets_add(&t, 52, TLS);
    hub_sockets_set_deadline(&t, 50, 5000);
    hub_sockets_set_deadline(&t, 51, 9000);
    hub_sockets_set_deadline(&t, 99, 1);   // not open: nothing
    CHECK(hub_sockets_find(&t, 50).deadline_us == 5000);
    CHECK(hub_sockets_find(&t, 99).owner == NULL);
    expire(&t, 4999);
    CHECK(shut_n == 0);
    expire(&t, 5000);   // due at its deadline, not after
    CHECK(shut_n == 1 && was_shut(50));
    // Not closed yet: named again.
    expire(&t, 6000);
    CHECK(shut_n == 1 && was_shut(50));
    expire(&t, 9000);
    CHECK(shut_n == 2 && was_shut(50) && was_shut(51) && !was_shut(52));
    // Signed in: the deadline is cleared and the socket stays.
    hub_sockets_set_deadline(&t, 51, 0);
    expire(&t, 1000000);
    CHECK(shut_n == 1 && was_shut(50));
    // Closed: its deadline goes with it, and a new socket on that number starts without one.
    CHECK(hub_sockets_forget(&t, 50, HTTP));
    expire(&t, 1000000);
    CHECK(shut_n == 0);
    hub_sockets_add(&t, 50, HTTP);
    CHECK(hub_sockets_find(&t, 50).deadline_us == 0);
    expire(&t, 1000000);
    CHECK(shut_n == 0);
}

static void test_full(void)
{
    hub_sockets_t t = {0};
    uint64_t gens[HUB_SOCKETS_MAX];
    for (int i = 0; i < HUB_SOCKETS_MAX; i++) {
        gens[i] = hub_sockets_add(&t, 100 + i, i % 2 ? TLS : HTTP);
        CHECK(gens[i] != 0);
        hub_sockets_set_deadline(&t, 100 + i, 10);
    }
    // Refused, and nothing it held is disturbed.
    CHECK(hub_sockets_add(&t, 200, HTTP) == 0);
    CHECK(hub_sockets_find(&t, 200).owner == NULL);
    CHECK(!hub_sockets_forget(&t, 200, HTTP));
    for (int i = 0; i < HUB_SOCKETS_MAX; i++) CHECK(hub_sockets_may_shut(&t, 100 + i, i % 2 ? TLS : HTTP, gens[i]));
    expire(&t, 10);
    CHECK(shut_n == HUB_SOCKETS_MAX);
    // One closes: the next socket takes its slot.
    CHECK(hub_sockets_forget(&t, 107, TLS));
    uint64_t g = hub_sockets_add(&t, 200, HTTP);
    CHECK(g > gens[HUB_SOCKETS_MAX - 1]);
    CHECK(hub_sockets_find(&t, 200).conn_gen == g);
    CHECK(hub_sockets_add(&t, 201, HTTP) == 0);
}

static void test_generation_wraps(void)
{
    // After the last generation comes 1, never 0 (0 means "no connection").
    hub_sockets_t t = {.seq = UINT64_MAX - 1};
    CHECK(hub_sockets_add(&t, 60, HTTP) == UINT64_MAX);
    uint64_t g = hub_sockets_add(&t, 61, HTTP);
    CHECK(g == 1);
    CHECK(hub_sockets_may_shut(&t, 61, HTTP, 1));
}

static void looks(hub_sockets_t *t, const int *fds, size_t n, int64_t now)
{
    shut_n = 0;
    hub_sockets_handshakes(t, fds, n, now, 5000, shut);
}

static void test_handshakes(void)
{
    hub_sockets_t t = {0};
    // Two sockets in their handshake, one already handed over (registered).
    hub_sockets_add(&t, 40, TLS);
    const int fds[] = {40, 41, 42};
    looks(&t, fds, 3, 1000);       // first seen: the clocks start
    CHECK(shut_n == 0);
    looks(&t, fds, 3, 5999);
    CHECK(shut_n == 0);
    looks(&t, fds, 3, 6000);       // 5000 after the first look: both, never the registered one
    CHECK(shut_n == 2 && was_shut(41) && was_shut(42) && !was_shut(40));
    // 41's handshake ends (registered by on_open): no longer timed, even when listed.
    hub_sockets_add(&t, 41, TLS);
    looks(&t, fds, 3, 7000);
    CHECK(shut_n == 1 && was_shut(42));
    // 42 closes (on_close): its number, reused by a new connection, starts a new clock.
    hub_sockets_handshake_end(&t, 42);
    looks(&t, fds, 3, 7000);
    CHECK(shut_n == 0);
    looks(&t, fds, 3, 11999);
    CHECK(shut_n == 0);
    looks(&t, fds, 3, 12000);
    CHECK(shut_n == 1 && was_shut(42));
    // Not listed on one look (closed without a call here): forgotten, and timed afresh.
    looks(&t, fds, 2, 13000);
    CHECK(shut_n == 0);
    looks(&t, fds, 3, 13000);
    CHECK(shut_n == 0);
    looks(&t, fds, 3, 17999);
    CHECK(shut_n == 0);
    // A registered socket that closes and comes back in a handshake is timed from then.
    CHECK(hub_sockets_forget(&t, 41, TLS));
    hub_sockets_handshake_end(&t, 41);
    looks(&t, fds, 3, 18000);
    CHECK(shut_n == 1 && was_shut(42));
    looks(&t, fds, 3, 23000);
    CHECK(shut_n == 2 && was_shut(41) && was_shut(42));
    // The same number registered by the other listener is not in a handshake here.
    hub_sockets_t u = {0};
    hub_sockets_add(&u, 43, HTTP);
    const int other[] = {43, -1};
    looks(&u, other, 2, 0);
    looks(&u, other, 2, 100000);
    CHECK(shut_n == 0);
    // More sockets than the table holds: the rest are timed once a slot frees.
    hub_sockets_t v = {0};
    int many[HUB_SOCKETS_MAX + 1];
    for (int i = 0; i <= HUB_SOCKETS_MAX; i++) many[i] = 100 + i;
    looks(&v, many, HUB_SOCKETS_MAX + 1, 0);
    looks(&v, many, HUB_SOCKETS_MAX + 1, 5000);
    CHECK(shut_n == HUB_SOCKETS_MAX && !was_shut(100 + HUB_SOCKETS_MAX));
    looks(&v, many + 1, HUB_SOCKETS_MAX, 5000);   // 100 gone: the last one takes its slot
    looks(&v, many + 1, HUB_SOCKETS_MAX, 9999);
    CHECK(shut_n == HUB_SOCKETS_MAX - 1 && !was_shut(100 + HUB_SOCKETS_MAX));
    looks(&v, many + 1, HUB_SOCKETS_MAX, 10000);
    CHECK(shut_n == HUB_SOCKETS_MAX && was_shut(100 + HUB_SOCKETS_MAX));
}

int main(void)
{
    test_add_find();
    test_recycled_fd();
    test_forget_unregistered();
    test_deadlines();
    test_full();
    test_generation_wraps();
    test_handshakes();
    printf("test_sockets: %d checks passed\n", checks);
    return 0;
}
