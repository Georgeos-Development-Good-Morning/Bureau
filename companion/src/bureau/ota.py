"""Send new firmware to the board over Wi-Fi: `bureau update bureau.bin`.

The board writes it to its spare firmware slot and restarts into it. If the new
firmware can't get back onto Wi-Fi, the board returns to the old one at its
next restart.
"""

from __future__ import annotations

import urllib.error
import urllib.request
from pathlib import Path

from .protocol import printable

# The board is on the LAN: straight to it, never through the system's proxy (urlopen would
# use one, and hand it the token and the image).
_direct = urllib.request.build_opener(urllib.request.ProxyHandler({}))

ESP_IMAGE_MAGIC = 0xE9   # first byte of every ESP32 application image
SIG_SECTOR = 4096        # a signed image ends with one sector of signature blocks
SIG_MAGIC, SIG_RSA = 0xE7, 0x02


def is_signed(image: bytes) -> bool:
    """True if the image carries an ESP-IDF Secure Boot V2 (RSA) signature sector, as
    `firmware/tools/signing.sh sign` appends. Only the board can tell whether the key is right."""
    return (len(image) >= 2 * SIG_SECTOR and len(image) % SIG_SECTOR == 0
            and image[-SIG_SECTOR] == SIG_MAGIC and image[-SIG_SECTOR + 1] == SIG_RSA)


def send_update(host: str, port: int, token: str, path: str, force: bool = False) -> bool:
    try:
        image = Path(path).read_bytes()
    except OSError as e:
        print(f"can't read {path}: {e}")
        return False
    if not image or image[0] != ESP_IMAGE_MAGIC:
        print(f"{path} doesn't look like ESP32 firmware (expected bureau.bin from the firmware build)")
        return False
    if not token:
        print("no board token set; run `bureau pair` first")
        return False
    if not is_signed(image):
        print("note: this image is not signed. Boards running signed-update firmware refuse it "
              "(see docs/SECURITY.md); others accept it.")
    print(f"sending {len(image) / 1024:.0f} KB to {host}; the screen shows progress...")
    headers = {"X-Bureau-Token": token, "Content-Type": "application/octet-stream"}
    if force:
        headers["X-Bureau-Force"] = "1"   # install even if older than the board's firmware
    req = urllib.request.Request(f"http://{host}:{port}/update", data=image, method="POST", headers=headers)
    try:
        with _direct.open(req, timeout=180) as resp:
            print(printable(resp.read(2048).decode(errors="replace"), 400).strip() or "done")
            return True
    except urllib.error.HTTPError as e:
        print(f"the board refused the update: {e.code} {printable(e.read(2048).decode(errors='replace'), 400).strip()}")
    except Exception as e:
        print(f"update failed: {e}")
    return False
