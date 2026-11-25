#!/usr/bin/env bash
# Builds the three home-screen prototypes against the LVGL already compiled by ../build.sh
# and renders every variant into shots/ (needs ImageMagick's `convert` for the PNGs).
#   ./build_concepts.sh          build + render all
#   ./build_concepts.sh build    build only
set -euo pipefail
cd "$(dirname "$0")"
SIM=..
[ -f $SIM/build/liblvgl.a ] || (cd $SIM && ./build.sh)
mkdir -p build shots
(cd ../../main/fonts && ld -r -b binary -o ../../sim/concepts/build/fonts.o Inter-Medium.ttf Inter-SemiBold.ttf)
FLAGS="-O1 -DLV_CONF_INCLUDE_SIMPLE -I. -I$SIM -I$SIM/stub -I$SIM/build/lvgl"
gcc $FLAGS -Wall -Wno-unused-parameter -Wno-unused-function concepts_main.c concept_a.c concept_b.c concept_c.c \
    build/fonts.o $SIM/build/liblvgl.a -lm -o build/concepts
[ "${1:-}" = build ] && exit 0
shot() { # name concept lang state [tap]
  CX_TAP="${5:-}" ./build/concepts build/$1.ppm $2 $3 $4 | sed "s/^/$1: /"
  convert build/$1.ppm shots/$1.png
}
for c in a b c; do
  shot concept_$c        $c en all
  shot concept_${c}_fr   $c fr all
  shot concept_${c}_nogpu_idle $c en macidle
done
shot concept_c_busy c en busy
shot concept_a_launcher a en all "734,452"
shot concept_b_launcher b fr all "540,438"
shot concept_c_launcher c en all "760,26"
