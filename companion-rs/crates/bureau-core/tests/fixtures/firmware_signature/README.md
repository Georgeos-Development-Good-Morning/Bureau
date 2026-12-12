# Firmware signature fixtures (test only)

A 6,000-byte dummy image (`0xE9`, then `(i*7+3) & 0xff` for i = 1..5999, with an app descriptor
at byte 32: magic `0xABCD5432` and version `9.9.1`, so `ota::check_image` takes it), signed by ESP-IDF 6.1.1's
own `espsecure sign_data --version 2` with two throwaway RSA-3072 keys made by
`espsecure generate_signing_key --version 2 --scheme rsa3072`. The private keys were discarded:
nothing here can sign anything. The images prove that `bureau_core::firmware_signature` reads
what the real signer writes.

| file | SHA-256 of the key's DER SubjectPublicKeyInfo |
|---|---|
| `test-key-a-signed.bin` | `e7b15803f05c3e4833c70023fc55429bb8205ac52ddb491d21e6ad242bf730ab` |
| `test-key-b-signed.bin` | `e582e402230b7eaa37812923e9fdca710fc3b4258a7e18d5283c965c407d23ae` |

These digests are computed the way the release workflows compute `BUREAU_SIGNING_PUBKEY_SHA256`.
