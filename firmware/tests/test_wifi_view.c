// The Wi-Fi view (main/ui_wifi_view.c): one judgement of the board's own signal for Home,
// Settings, set-up and the hardware test. Run by build.sh.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "ui_wifi_view.h"

static int checks;
#define CHECK(x) do { checks++; if (!(x)) { fprintf(stderr, "%s:%d: CHECK(%s) failed\n", __FILE__, __LINE__, #x); exit(1); } } while (0)
#define CHECK_STR(a, b) do { checks++; if (strcmp((a), (b)) != 0) { fprintf(stderr, "%s:%d: \"%s\" != \"%s\"\n", __FILE__, __LINE__, (a), (b)); exit(1); } } while (0)

#define DASH "\xE2\x80\x94"

static ui_wifi_view_t v;

static void at(int rssi) { ui_wifi_view(true, "Maison", rssi, "192.168.1.42", &v); }

int main(void)
{
    // The edges: -55 excellent, -67 good, -77 fair, below that weak (one bar), and only then Home warns.
    at(-55);
    CHECK(v.bars == 4); CHECK_STR(v.words, "Excellent signal"); CHECK(!v.weak);
    at(-56);
    CHECK(v.bars == 3); CHECK_STR(v.words, "Good signal");
    at(-67);
    CHECK(v.bars == 3);
    at(-68);
    CHECK(v.bars == 2); CHECK_STR(v.words, "Fair signal"); CHECK(!v.weak); CHECK_STR(v.warning, "");
    at(-70);  // once "weak" on Home and "Fair" in Settings: now fair in both
    CHECK(!v.weak); CHECK_STR(v.detail, "Fair signal \xC2\xB7 -70 dBm");
    at(-77);
    CHECK(v.bars == 2); CHECK(!v.weak);
    at(-78);
    CHECK(v.bars == 1); CHECK_STR(v.words, "Weak signal"); CHECK(v.weak);
    CHECK(strstr(v.warning, "Weak Wi-Fi here (-78 dBm)") == v.warning);
    CHECK_STR(v.numbers, "-78 dBm \xC2\xB7 192.168.1.42");
    CHECK(v.on); CHECK_STR(v.name, "Maison"); CHECK(v.has_ip); CHECK_STR(v.ip, "192.168.1.42");
    CHECK(ui_wifi_bars(-90) == 1 && ui_wifi_bars(-30) == 4);

    // 0 is unknown: no "0 dBm", no bars, no words, no warning; the address instead.
    at(0);
    CHECK(v.bars == 0); CHECK(v.words == NULL); CHECK(!v.weak); CHECK_STR(v.warning, "");
    CHECK_STR(v.detail, "192.168.1.42"); CHECK_STR(v.numbers, "192.168.1.42");
    CHECK(strstr(v.detail, "dBm") == NULL);
    CHECK(ui_wifi_bars(0) == 0);

    // No address, or 0.0.0.0 (not given one yet): a dash, never the zeros.
    ui_wifi_view(true, "Maison", 0, "0.0.0.0", &v);
    CHECK(!v.has_ip); CHECK_STR(v.ip, DASH); CHECK_STR(v.detail, DASH);
    ui_wifi_view(true, "Maison", -60, "", &v);
    CHECK(!v.has_ip); CHECK_STR(v.numbers, "-60 dBm \xC2\xB7 " DASH);
    ui_wifi_view(true, "Maison", -60, NULL, &v);
    CHECK(!v.has_ip); CHECK_STR(v.detail, "Good signal \xC2\xB7 -60 dBm");

    // Not connected, or connected to no name: nothing about a signal, whatever the radio said.
    ui_wifi_view(false, "Maison", -80, "192.168.1.42", &v);
    CHECK(!v.on); CHECK_STR(v.name, "Not connected"); CHECK(!v.weak); CHECK(v.bars == 0); CHECK(!v.has_ip);
    ui_wifi_view(true, "", -60, "192.168.1.42", &v);
    CHECK(!v.on);
    ui_wifi_view(true, NULL, -60, NULL, &v);
    CHECK(!v.on);

    // A name that isn't UTF-8 (an access point may send any 32 bytes) is shown as one line.
    ui_wifi_view(true, "Caf\xE9\n5", -60, NULL, &v);
    CHECK(v.on); CHECK(strchr(v.name, '\n') == NULL);

    printf("test_wifi_view: %d checks passed\n", checks);
    return 0;
}
