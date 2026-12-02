# Every web route goes through one gate

Who may call each route of the board's web server was decided in four places that had drifted
apart: `ws_origin_check` in `hub_server.c` (a page of the board's own site, with the board's Host),
`caller_ok` in `ota.c` (no Origin, paired, token, but no Host check), `allowed` in `debug_web.c`
(a pure `hub_debug_gate`, then a copy of the token check) and `host_refused` / `same_origin` in
`shopping_web.c` (421 and 403). Which listener (port 443 or port 80) served which route was two
register lists kept by hand in `hub_server.c`. Turning plaintext off (docs/WSS_PLAN.md, phase 6)
meant finding every one of them.

Now there is one table, `HUB_ROUTES[]` (`hub_routes.c`, pure data, every row checked in
`tests/test_hub.c`): path, method, handler, a kind, and a column per listener. Both servers are
registered from it; `hub_server.c` maps each row to its handler. The kind says who may call:
`hub_route_gate()` (`hub_proto.c`, pure, tested in `tests/test_hub.c` for every kind against
Origin, Host, paired, token, listener and setting) returns "go on" or a status (401, 403, 421)
and a sentence. One adapter in `hub_server.c` reads the headers, asks, and sends the refusal;
every route but the WebSocket is registered through one wrapper that does this before its
handler runs. The WebSocket is gated in the pre-handshake callback, the only place ESP-IDF lets
it be. The route modules (`ota.c`, `ota_ask.c`, `debug_web.c`, `shopping_web.c`) export handlers
and register nothing.

| Kind | Routes | Refused when |
|---|---|---|
| `WS` | `/ws` | an `Origin` is present and Host is not the board's or Origin is not the Host's site (403); the token is the session's |
| `UPDATE` | `/update`, `/update/request`, `/update/status` | Host not the board's, on port 80 (421); any `Origin` (403); nobody paired (403); bad token (401, pauses that sender) |
| `DEBUG` | `/debug/screenshot`, `/debug/perf` | the setting is off (403); Host not the board's, or Origin not the Host's site (403); nobody paired (403); bad token (401) |
| `PAGE` | `/`, `GET /api/shopping` | Host not the board's (421) |
| `PAGE_POST` | `POST /api/shopping` | Host not the board's (421); Origin not the Host's site (403) |

Any kind is also refused on a listener the table does not give it (`plain` column false on port
80), so phase 6 flips `PLAIN_WS`, `PLAIN_UPDATE` and `PLAIN_DEBUG` in one place.

## Considered options

- **No Host check on `/update*`, only "no Origin".** Rejected (it was the first version): browsers
  send Origin with every POST, but not with a same-origin GET. A page that re-points its own
  name at the board (DNS rebinding) is same-origin, so its `GET /update/status` carries no
  Origin. It could not guess a token, but each wrong one pauses the sender's address, and that
  is the address of the companion on the same computer: the tab could keep it signed out. Its
  Host is the page's own name, so checking Host (as `/debug/*` and the shopping page do) refuses
  it before the token. The cost: the companion must reach the board by its own address,
  `<name>` or `<name>.local` (`hub_host_allowed`), not by another DNS or VPN name; `/debug/*`
  already required that.
- **Spot browsers by their `Sec-Fetch-*` headers.** Not enough: browsers send them only to
  https or localhost addresses, so a rebinding page on port 80 sends none, and on port 443 the
  page fails the certificate check before it can send anything.
- **Each handler calls the gate itself.** Rejected for the wrapper: a handler that forgets is an
  open route. The wrapper makes the gate impossible to skip for anything in the table.
- **A token argument instead of a callback.** Rejected: reading the token has a side effect (a
  wrong token pauses its sender), which must happen only when every other check has passed.

## Consequences

- A new route is a row in `HUB_ROUTES[]` (and its handler in `hub_server.c`) and, if none of the
  five kinds fit, a kind and its tests.
- Phase 6 refuses a plaintext route with 403 today; if the plan keeps 426 for `/update*`, that is
  one line in `hub_route_gate`.
- A refused update request (wrong token) no longer hides the update progress sheet; only the
  request that owns the image write does.
