#pragma once

#include <stdbool.h>
#include <stdint.h>

// Before saving a new identity or reading any tokens. A legacy list may be adopted only
// alongside the original, successfully loaded key and certificate.
bool pair_store_bind(const uint8_t fingerprint[32], bool loaded);

// The whole start-up step: bind, then `save` a new identity (not one that was loaded). In that
// order, so a new identity is never on flash beside the old one's computers. False: no pairing.
bool pair_store_adopt(const uint8_t fingerprint[32], bool loaded, bool (*save)(void));

// Called with new pairing disabled. Forget the computers durably before touching either key.
bool pair_store_renew(void);
