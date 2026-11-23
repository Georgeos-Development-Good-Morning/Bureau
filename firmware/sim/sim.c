// Renders the home screen on your PC (no board needed) and writes a .ppm image.
// Build with ./build.sh, then: ./build/sim preview.ppm [fr]
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>
#include "lvgl.h"
#include "ui.h"
static uint32_t fb[800*480];
static uint32_t ms;
static uint32_t tick(void){return ms;}
bool hub_server_pc_online(void){return true;}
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
  ui_set_capabilities(CAP_STATS_CPU|CAP_STATS_RAM|CAP_STATS_GPU|CAP_MEDIA|CAP_SHORTCUTS);
  ui_shortcut_t sc[6]={{"github","GitHub"},{"vscode","VS Code"},{"claude","Claude Code"},{"mute","Mic mute"},{"deploy","Deploy"},{"lock","Lock"}}; if(fr) strcpy(sc[5].label,"Verrouiller");
  ui_set_shortcuts(sc,6);
  ui_set_lang_fr(fr);
  ui_stats_t s={.cpu_load=23.4,.ram_used_mb=14540,.ram_total_mb=32768,.ram_pct=44.4,.gpu_load=61,.net_down_kbps=0};
  ui_set_stats(&s);
  ui_set_media(true,"Midnight City","M83");
  run(200);
  dump(argv[1]);
  return 0;}
