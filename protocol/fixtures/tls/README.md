# Board TLS identities (test only)

Two throwaway identities made by the board's own code (`firmware/main/tls_identity.c`, through
`firmware/tests/test_tls_identity.c`): `tls_test` and `tls_other`, each an ECDSA P-256 key (SEC1
DER) and its self-signed certificate (DER). They are not any real board's identity.

`companion-rs/crates/bureau-core/tests/tls_board_identities.rs` runs real TLS 1.2 handshakes with
them through the companion's pinned verifier. `firmware/tests/build.sh` runs the same test on
freshly made identities (`BUREAU_TLS_IDENTITY_DIR=firmware/tests/build`). To refresh these files,
run `firmware/tests/build.sh` and copy `build/tls_{test,other}.{crt,key}.der` here.
