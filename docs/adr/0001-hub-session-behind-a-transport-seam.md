# The hub session never touches a socket

The board's sign-in, pairing, takeover and stale-send rules used to call `esp_http_server`
directly, so host tests reached only the predicates pulled out of them, and five fixes in a row
landed in the untested wiring. The rules now live in `hub_session.c`, which takes frames in
and sends frames out through a small transport seam (`hub_port_*`); `hub_server.c` is the
`esp_http_server` adapter and `firmware/tests/test_session.c` is an in-memory one.

## Considered options

- **Keep extracting predicates** (`hub_session_current`, `hub_hello_must_wait`). Rejected: the
  bugs were in the order of operations between them, which a predicate test cannot see.
- **Drive the simulator through the session too.** Rejected: the session calls the computer
  away after 5 s without a message, so the simulator would have to send a heartbeat every
  second, which changes the chart history every screenshot is drawn from. The simulator
  stands in for the session where the UI uses it, and sends its messages through the message
  table instead.

## Consequences

- A new rule about who is signed in goes in `hub_session.c` with a test in `test_session.c`,
  not in `hub_server.c`.
- The session is single-threaded by contract: frames arrive on the web server task only.
  Safe from other tasks: `hub_session_online()`, `hub_session_number()`,
  `hub_session_send_action()` and, with the display lock held, `hub_session_dropped()` and
  `hub_session_set_screen()`. Everything else is the web server task's (`hub_session.h`).
- The socket table (which listener owns each socket, its connection generation, its receive
  deadline) is on the testable side too: `hub_sockets.c`, pure, with `tests/test_sockets.c`.
  `hub_server.c` keeps the mutex and the real `shutdown()`, and asks the table whether a
  generation may still be shut down (2026-12-05).
