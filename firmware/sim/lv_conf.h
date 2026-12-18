#ifndef LV_CONF_H
#define LV_CONF_H
/* 32 by default (renders.sha256); build.sh --depth 16 builds the panel's RGB565 instead. */
#ifndef LV_COLOR_DEPTH
#define LV_COLOR_DEPTH 32
#endif
#define LV_USE_STDLIB_MALLOC LV_STDLIB_CLIB
#define LV_USE_STDLIB_STRING LV_STDLIB_CLIB
#define LV_USE_STDLIB_SPRINTF LV_STDLIB_CLIB
#define LV_FONT_MONTSERRAT_14 1
#define LV_FONT_MONTSERRAT_24 1
#define LV_FONT_MONTSERRAT_32 1
#define LV_USE_TINY_TTF 1
#define LV_USE_QRCODE 1   /* the Shopping page's "add from your phone" code */
#define LV_USE_OS LV_OS_NONE
#define LV_BUILD_EXAMPLES 0
#endif
