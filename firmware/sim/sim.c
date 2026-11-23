// Renders the home screen on your PC (no board needed) and writes a .ppm image.
// Build with ./build.sh, then: ./build/sim preview.ppm [en|fr] [state]
// state: (none) = everything on, "mac" = no GPU tile, "idle" = nothing playing,
// "busy" = high load, "bare" = stats only, "offline" = no PC connected.
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "lvgl.h"
#include "ui.h"
static uint32_t fb[800*480];
static uint32_t ms;
static uint32_t tick(void){return ms;}
static bool online=true;
bool hub_server_pc_online(void){return online;}
void hub_server_send_action(const char*k,const char*i){printf("action %s %s\n",k,i);}
static void flush(lv_display_t*d,const lv_area_t*a,uint8_t*px){
  int w=lv_area_get_width(a);
  for(int y=a->y1;y<=a->y2;y++) memcpy(&fb[y*800+a->x1], px+(y-a->y1)*w*4, w*4);
  lv_display_flush_ready(d);
}
static void run(int n){for(int i=0;i<n;i++){ms+=10;lv_timer_handler();}}
static void dump(const char*path){
  FILE*f=fopen(path,"wb");fprintf(f,"P6\n800 480\n255\n");
  for(int i=0;i<800*480;i++){uint32_t c=fb[i];fputc((c>>16)&255,f);fputc((c>>8)&255,f);fputc(c&255,f);}
  fclose(f);}
int main(int argc,char**argv){
  setenv("TZ","EST5EDT,M3.2.0,M11.1.0",1);tzset();
  lv_init(); lv_tick_set_cb(tick);
  lv_display_t*d=lv_display_create(800,480);
  static uint32_t buf[800*480];
  lv_display_set_buffers(d,buf,NULL,sizeof(buf),LV_DISPLAY_RENDER_MODE_PARTIAL);
  lv_display_set_flush_cb(d,flush);
  ui_init();
  bool fr = argc>2 && strcmp(argv[2],"fr")==0;
  const char*st = argc>3 ? argv[3] : "";
  uint32_t caps=CAP_STATS_CPU|CAP_STATS_RAM|CAP_STATS_GPU|CAP_STATS_NET|CAP_MEDIA|CAP_SHORTCUTS;
  if(!strcmp(st,"mac")) caps&=~CAP_STATS_GPU;
  if(!strcmp(st,"bare")) caps=CAP_STATS_CPU|CAP_STATS_RAM;
  if(!strcmp(st,"offline")){ online=false; caps=CAP_STATS_CPU|CAP_STATS_RAM; }
  ui_set_capabilities(caps);
  ui_shortcut_t sc[6]={{"github","GitHub"},{"vscode","VS Code"},{"claude","Claude Code"},{"mute","Mic mute"},{"deploy","Deploy"},{"lock","Lock"}}; if(fr) strcpy(sc[5].label,"Verrouiller");
  ui_set_shortcuts(sc,6);
  ui_set_lang_fr(fr);
  if(online){
    ui_stats_t s={.cpu_load=23.4,.cpu_temp=54,.ram_used_mb=14540,.ram_total_mb=32768,.ram_pct=44.4,
                  .gpu_load=61,.gpu_temp=62,.vram_used_mb=3100,.vram_total_mb=8192,
                  .net_down_kbps=2311.9,.net_up_kbps=120.4};
    if(!strcmp(st,"busy")){ s.cpu_load=96; s.cpu_temp=88; s.ram_pct=84; s.ram_used_mb=27525; }
    ui_set_stats(&s);
    ui_media_t m={.playing=true,.title="Midnight City",.artist="M83",.position_s=73,.duration_s=243};
    ui_set_media(strcmp(st,"idle") ? &m : NULL);
  }
  run(200);
  dump(argv[1]);
  return 0;}
