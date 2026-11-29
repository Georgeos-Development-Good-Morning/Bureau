#define _GNU_SOURCE
// Renders the home screen on your PC (no board needed) and writes a .ppm image.
// Build with ./build.sh, then: ./build/sim preview.ppm [en] [state] [tab]  (the UI is English only;
// the second argument is kept so old command lines still work)
// state: "all" = everything on (default), "mac" = no GPU, "idle" = nothing playing,
// "busy" = high load, "bare" = stats only, "offline" = no PC connected,
// "tour" = visit every tab and write one frame every 40 ms (preview-000.ppm, ...),
// "watch" = stay on the given tab and write 8 seconds of frames,
// "stale" = stats arrive, then the PC goes away for 4 minutes ("last seen"),
// "extreme" = 100 % everywhere, 105 °C, 9999 Mb/s, an empty disk, an 80-character title,
// "notemp" = no temperatures reported, "paused" = the track is paused.
// tab: home (default), system, music, shortcuts, lights, shopping, transit, agenda, github, weather, settings,
//      the set-up screens (sim_net.c: wifi, wifi-scanning, wifi-empty, wifi-pass, wifi-pass-shown,
//      wifi-connecting, wifi-fail, wifi-fail-notfound, wifi-fail-timeout, pair, settings-wifi, settings-pc),
//      "apps" for Home with the "All apps" sheet open, "ambient" for Standby (a long press on the
//      clock), or "perf" for System's performance mode.
// BUREAU_FACE=digital|analog picks Standby's clock face. BUREAU_IDLE=1 lets Standby open by itself
// after two idle minutes (off otherwise, so BUREAU_WAIT doesn't end on Standby).
// BUREAU_PRESS="x,y" holds a finger there while the image is written (press feedback).
// BUREAU_THEME=midnight|aurora|frost picks the theme (as if chosen in Settings).
// BUREAU_CLOCK="9:41" freezes the clock at that time (today's date), for repeatable screenshots.
// BUREAU_DAYS=3 moves the date 3 days on (e.g. to see Monday's greeting).
// Standby shows its morning summary from 6:00 to 10:00 (e.g. BUREAU_CLOCK=7:30); BUREAU_OFF=25 turns it off.
// BUREAU_AGE=200: 200 s pass with no message before the image (before Standby opens with "ambient":
// its morning bus card then shows stale data).
// BUREAU_DND=1|night: do not disturb on, or during the night hours (23:00-7:00 here).
// BUREAU_ACCENT=E0603A gives the track an artwork accent colour (RRGGBB); BUREAU_ACCENT=0 none.
// BUREAU_ART=0 shows no album cover. BUREAU_WAIT=400 lets 400 more seconds pass before the image.
// BUREAU_UPDATE=42 shows the firmware update screen at 42 %.
// BUREAU_SHOP=0 starts with an empty shopping list.
// BUREAU_LIGHTS=link: two lights whose state is unknown because the companion is still looking for
// one and can't reach the other (`link` in PROTOCOL.md). "link3": only the first three lights (tall
// cards); "none": no lights at all (the empty page); "onoff3": three tall cards, the third an
// Apple switch with On / Off buttons.
// BUREAU_LIGHTS=color: the desk lamp takes colours (orange, 0xFF7A00) and has 6 scenes (one with a
// 23-byte name), the TV strip takes colours and shows a warm white (2700 K), no scenes; the bedroom
// light can't change colour; plus an Apple scene button (3 tall cards). "color6": six short cards
// ("color6link": with the two lights of "link" away),
// four with a colour button (one whose colour is unknown). "color8": the desk lamp has 8 scenes,
// all 23-byte names. "colorlink": "color" with the TV strip not responding and the bedroom light
// being looked for (no colour button on either). BUREAU_BLE=1: those two are Bluetooth lights.
// BUREAU_TAP="x,y" taps that point (after the tab is shown) before the image is written.
// BUREAU_OFF="0,3" starts with those settings flipped (numbers are the SET_* order).
// BUREAU_CLAUDE=none|working|permission|question|input|mixed|nousage|stale|four announces the `claude`
// capability and sends that Claude Code state (after the tab is shown, so a new permission
// prompt toasts unless the Claude tab is open). The "claude" tab alone means "mixed".
// "question": a permission, a question and a reply waiting; "question1": only a question.
//   none: nothing yet (setup hint); working: one session working; permission: one waiting for
//   approval and one working; input: one waiting for a reply; mixed: one of each state;
//   nousage: sessions but no plan usage; stale: usage read 25 min ago, weekly window missing;
//   four: four sessions with long project names, usage at 87 % and 97 %.
// BUREAU_CLAUDE_SEQ=repeat|new|away: what happens 3 s after that first message (see below).
// BUREAU_NEXT=1 with "watch": a new track after 2 s (accent 3A9BD9, or BUREAU_NEXT_ACCENT), paused after 5 s.
// BUREAU_SEEK=1: the player can seek (`can_seek`). BUREAU_VOLUME=62: the computer can set its
// volume and it is at 62 (`can_volume`, `volume`).
// BUREAU_DRAG="x0,y0,x1,y1": a finger presses at x0,y0, slides to x1,y1 and stays down while the
// image is written (BUREAU_DRAG_UP=1: it lifts first, so the image shows what was sent, pending).
// BUREAU_AFTER=5: then 5 s pass with no message from the companion (an unconfirmed seek reverts).
// BUREAU_RESULT="kind,id,ok[,error]": after the tap, the companion answers with an action_result,
// e.g. BUREAU_RESULT="shortcut,vscode,1" or "shortcut,deploy,0,not found" or "media,seek:120,0,timed out".
// BUREAU_SITES=failed: one site down and one whose check failed; "checkfailed": none down, two
// checks failed (DNS / timeout on the companion's side).
// BUREAU_ART=352: the cover arrives at 352 x 352 (art_max), drawn 1:1 on the Music page.
// BUREAU_CAPS=7|all: the ESP32-S3-Touch-LCD-7 (default: microSD, no clock chip) or every optional
// cap (sim_board.c: adds backlight level, clock chip, speaker, mic and battery level, to exercise
// the UI hidden on the real board). With a dimming backlight the image is darkened by its level.
// BUREAU_BRIGHT="80,20": the saved brightness and night brightness; BUREAU_VOL=40: the volume.
// BUREAU_IDLE_OFF=10: the screen turns off after 10 minutes without a touch (Settings > Screen);
// with BUREAU_WAIT the number of areas drawn during the wait is printed ("drawn while waiting").
// BUREAU_STANDBY=5: Standby opens after 5 idle minutes (with BUREAU_IDLE=1).
// BUREAU_SCROLL=9999 scrolls the first list with more below that far down before the image.
// Extra tabs: "selftest" (Settings > About > Hardware test), "settings-look|home|apps|display|
// sound|about" (that Settings section; "sound" only with a speaker).
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <math.h>
#include <time.h>
#include "lvgl.h"
#include "ui.h"
#include "settings.h"
#include "shopping.h"
size_t shop_store_load(char*buf,size_t cap){ return 0; }
void shop_store_save(const char*buf,size_t len){ printf("list saved (%d bytes)\n",(int)len); }
static bool sim_ambient_idle;
void settings_load(settings_t*s){ settings_defaults(s);
  s->on[SET_AMBIENT]=sim_ambient_idle;
  if(getenv("BUREAU_FACE")) s->on[SET_AMBIENT_ANALOG]=!strcmp(getenv("BUREAU_FACE"),"analog");
  const char*th=getenv("BUREAU_THEME");
  if(th){ s->on[SET_THEME_AURORA]=!strcmp(th,"aurora"); s->on[SET_THEME_FROST]=!strcmp(th,"frost"); }
  const char*dnd=getenv("BUREAU_DND");
  if(dnd){ s->on[SET_DND]=!strcmp(dnd,"1")||!strcmp(dnd,"on"); s->on[SET_DND_NIGHT]=!strcmp(dnd,"night"); }
  for(const char*p=getenv("BUREAU_OFF"); p&&*p; p=strchr(p,',')?strchr(p,',')+1:""){ int i=atoi(p); if(i>=0&&i<SET_COUNT) s->on[i]=!s->on[i]; }
  int day,night; if(getenv("BUREAU_BRIGHT")){ int n=sscanf(getenv("BUREAU_BRIGHT"),"%d,%d",&day,&night);
    if(n>=1){ s->num[SETN_BRIGHTNESS]=settings_num_clamp(SETN_BRIGHTNESS,day); }
    if(n==2) s->num[SETN_NIGHT_BRIGHTNESS]=settings_num_clamp(SETN_NIGHT_BRIGHTNESS,night); }
  if(getenv("BUREAU_VOL")) s->num[SETN_VOLUME]=settings_num_clamp(SETN_VOLUME,atoi(getenv("BUREAU_VOL")));
  if(getenv("BUREAU_IDLE_OFF")) s->num[SETN_IDLE_OFF_MIN]=settings_num_clamp(SETN_IDLE_OFF_MIN,atoi(getenv("BUREAU_IDLE_OFF")));
  if(getenv("BUREAU_STANDBY")) s->num[SETN_STANDBY_MIN]=settings_num_clamp(SETN_STANDBY_MIN,atoi(getenv("BUREAU_STANDBY"))); }
// BUREAU_BATTERY="57" or "57,charging": the board has a battery at that level (the 7 inch has none).
#include "board_power.h"
bool board_power_get(int*pct,bool*charging){ const char*b=getenv("BUREAU_BATTERY"); if(!b||!*b) return false;
  *pct=atoi(b); *charging=strstr(b,"charging")!=NULL; return true; }
void ui_platform_backlight(bool on){ printf("backlight %s\n", on?"on":"off"); }
void settings_save(const settings_t*s){ printf("settings saved (brightness %d, night %d, volume %d)\n",s->num[SETN_BRIGHTNESS],s->num[SETN_NIGHT_BRIGHTNESS],s->num[SETN_VOLUME]); }
// Settings' rail: where a section's row is (ui_settings.c: 52 px rows 2 apart, or 48 with no
// gap when a speaker adds Sound; 8 px padding; the body starts at 64).
#include "board_caps.h"
int sim_rail_y(const char*sec){ static const char*const order[]={"look","home","apps","display","sound","wifi","pc","about"};
  bool snd=board_caps()&BOARD_CAP_SPEAKER; int h=snd?48:52,gap=snd?0:2,pos=0;
  for(int i=0;i<8;i++){ if(i==4&&!snd) continue; if(!strcmp(order[i],sec)) return 64+8+pos*(h+gap)+h/2; pos++; }
  return -1; }
extern int sim_backlight_pct(void);
// BUREAU_CLOCK: the program's own time() wins over the C library's.
time_t time(time_t*t){
  struct timespec ts; clock_gettime(CLOCK_REALTIME,&ts); time_t now=ts.tv_sec;
  const char*c=getenv("BUREAU_CLOCK"); int h,m;
  if(getenv("BUREAU_DAYS")) now+=(time_t)atoi(getenv("BUREAU_DAYS"))*86400;  // another day (Home's greetings)
  if(c && sscanf(c,"%d:%d",&h,&m)==2){ struct tm tm; localtime_r(&now,&tm); tm.tm_hour=h; tm.tm_min=m; tm.tm_sec=0; now=mktime(&tm); }
  if(t) *t=now;
  return now; }
static int count_objs(lv_obj_t*o){ int n=1; for(uint32_t i=0;i<lv_obj_get_child_count(o);i++) n+=count_objs(lv_obj_get_child(o,i)); return n; }
static uint32_t fb[800*480];
static uint32_t ms;
static uint32_t tick(void){return ms;}
static bool online=true;
bool hub_server_pc_online(void){return online;}
void hub_server_send_action(const char*k,const char*i){printf("action %s %s\n",k,i);}
void hub_server_revalidate(void){printf("revalidate\n");}
static long sim_flushes;  // areas drawn (BUREAU_IDLE_OFF: shows that nothing is drawn while dark)
static void flush(lv_display_t*d,const lv_area_t*a,uint8_t*px){
  sim_flushes++;
  int w=lv_area_get_width(a);
  for(int y=a->y1;y<=a->y2;y++) memcpy(&fb[y*800+a->x1], px+(y-a->y1)*w*4, w*4);
  lv_display_flush_ready(d);
}
// A scripted finger, so taps can be tested: BUREAU_TAP="x,y" taps that point before the image is written.
static int tap_x,tap_y; static bool tap_down;
static void touch(lv_indev_t*i,lv_indev_data_t*d){d->point.x=tap_x;d->point.y=tap_y;d->state=tap_down?LV_INDEV_STATE_PRESSED:LV_INDEV_STATE_RELEASED;}
static void dump(const char*path);
static const char*frames; static int frame_no;
static void run(int n){for(int i=0;i<n;i++){ms+=10;lv_timer_handler();
  if(frames && i%4==3){char p[512];snprintf(p,sizeof p,"%s-%03d.ppm",frames,frame_no++);dump(p);}}}
static void dump(const char*path){
  FILE*f=fopen(path,"wb");fprintf(f,"P6\n800 480\n255\n");
  int bl=sim_backlight_pct();  // a dimming backlight, as the eye would see it
  for(int i=0;i<800*480;i++){uint32_t c=fb[i];fputc(((c>>16)&255)*bl/100,f);fputc(((c>>8)&255)*bl/100,f);fputc((c&255)*bl/100,f);}
  fclose(f);}
// A light as the parser leaves it: colour and white unknown (-1), no scenes.
static ui_light_t LT(const char*id,const char*name,bool scene,int on,int bri,int link,bool onoff){
  ui_light_t l; memset(&l,0,sizeof l); snprintf(l.id,sizeof l.id,"%s",id); snprintf(l.name,sizeof l.name,"%s",name);
  l.scene=scene; l.on=on; l.brightness=bri; l.link=link; l.can_on_off=onoff; l.color=-1; l.kelvin=-1; return l; }
static void LS(ui_light_t*l,const char*id,const char*name){ if(l->n_scenes>=UI_LIGHT_SCENES) return;
  ui_light_scene_t*s=&l->scenes[l->n_scenes++]; snprintf(s->id,sizeof s->id,"%s",id); snprintf(s->name,sizeof s->name,"%s",name); }
int main(int argc,char**argv){
  setenv("TZ","EST5EDT,M3.2.0,M11.1.0",1);tzset();
  lv_init(); lv_tick_set_cb(tick);
  lv_display_t*d=lv_display_create(800,480);
  static uint32_t buf[800*480];
  lv_display_set_buffers(d,buf,NULL,sizeof(buf),LV_DISPLAY_RENDER_MODE_PARTIAL);
  lv_display_set_flush_cb(d,flush);
  lv_indev_t*in=lv_indev_create(); lv_indev_set_type(in,LV_INDEV_TYPE_POINTER); lv_indev_set_read_cb(in,touch);
  const char*tabarg = argc>4 ? argv[4] : "";
  sim_ambient_idle = getenv("BUREAU_IDLE") && atoi(getenv("BUREAU_IDLE"));
  shopping_init();
  if(!getenv("BUREAU_SHOP") || atoi(getenv("BUREAU_SHOP"))){
    static const char*const things[]={"Milk","Eggs","Sourdough bread","Coffee beans","Tomatoes","Olive oil","Dish soap","Bananas","Crème fraîche"};
    for(int i=0;i<9;i++) shopping_add(things[i]);
    shopping_toggle(2); shopping_toggle(5);
  }
  ui_init();
  const char*st = argc>3 ? argv[3] : "";
  uint32_t caps=CAP_STATS_CPU|CAP_STATS_RAM|CAP_STATS_GPU|CAP_STATS_NET|CAP_STATS_DISK|CAP_TRANSIT|CAP_GITHUB|CAP_LIGHTS|CAP_COUNTDOWNS|CAP_UPTIME|CAP_MEDIA|CAP_SHORTCUTS;
  if(!strcmp(st,"mac")) caps&=~CAP_STATS_GPU;
  if(!strcmp(st,"bare")) caps=CAP_STATS_CPU|CAP_STATS_RAM;
  if(!strcmp(st,"offline")){ online=false; caps=CAP_STATS_CPU|CAP_STATS_RAM; }
  ui_set_capabilities(caps);
  ui_shortcut_t sc[6]={{"github","GitHub"},{"vscode","VS Code"},{"claude","Claude Code"},{"mute","Mic mute"},{"deploy","Deploy"},{"lock","Lock"}};
  ui_set_shortcuts(sc,6);
  // BUREAU_WX="code,is_day" picks another weather icon, e.g. BUREAU_WX=95,1 for a storm.
  // BUREAU_WXDATA=none: no weather at all; current: only now / high / low (no details, no
  // forecast); extreme: 46 °C next to -39 °C, a gale, UV 12 and a downpour, every day a storm.
  // The forecast starts at the clock's hour (BUREAU_CLOCK), read 5 minutes ago.
  const char*wxd=getenv("BUREAU_WXDATA"); if(!wxd) wxd="";
  ui_weather_t wx={.valid=true,.temp=-3.4,.high=1.2,.low=-6.8,.code=73,.is_day=false,
    .feels=-9.6,.humidity=86,.wind_kmh=23,.wind_dir=300,.uv=1.2,.rain_mm=4.6,.rain_pct=80,
    .sunrise=7*60+10,.sunset=16*60+13,.sunrise_next=7*60+11,.n_hours=UI_WX_HOURS,.n_days=UI_WX_DAYS};
  { time_t now=time(NULL); struct tm tm; localtime_r(&now,&tm);
    int mins=tm.tm_hour*60+tm.tm_min; wx.updated=mins>=5?mins-5:0;
    static const int hc[UI_WX_HOURS]={73,73,71,3,2,1,0,61}, hr[UI_WX_HOURS]={80,70,40,10,0,0,5,55};
    for(int i=0;i<UI_WX_HOURS;i++){ int h=(tm.tm_hour+3*i)%24;
      wx.hours[i]=(ui_weather_hour_t){.hour=h,.rain_pct=hr[i],.is_day=h>=7&&h<16,.code=hc[i],.temp=-3.4f+(i<4?i:7-i)*1.6f}; }
    static const int dc[UI_WX_DAYS]={73,3,2,61,95,0,45}, dr[UI_WX_DAYS]={80,5,0,65,90,0,20};
    static const float dh[UI_WX_DAYS]={1.2f,-2,0.5f,4,6.5f,-1,2}, dl[UI_WX_DAYS]={-6.8f,-9,-7.5f,-1,2,-8,-4};
    for(int i=0;i<UI_WX_DAYS;i++) wx.days[i]=(ui_weather_day_t){.wday=(tm.tm_wday+i)%7,.rain_pct=dr[i],.code=dc[i],.high=dh[i],.low=dl[i]};
    if(!strcmp(wxd,"extreme")){
      wx.temp=46.4f; wx.high=48.9f; wx.low=-38.6f; wx.code=95; wx.is_day=true; wx.feels=52.3f; wx.humidity=100;
      wx.wind_kmh=128; wx.wind_dir=45; wx.uv=12.4f; wx.rain_mm=85.3f; wx.rain_pct=100;
      for(int i=0;i<UI_WX_HOURS;i++){ wx.hours[i].temp=i%2?-38.6f:46.4f; wx.hours[i].code=95; wx.hours[i].rain_pct=100; }
      for(int i=0;i<UI_WX_DAYS;i++){ wx.days[i].high=48.9f; wx.days[i].low=-38.6f; wx.days[i].code=95; wx.days[i].rain_pct=100; }
    }
    if(!strcmp(wxd,"current")){
      wx.feels=UI_WX_NONE; wx.humidity=-1; wx.wind_kmh=-1; wx.wind_dir=-1; wx.uv=-1; wx.rain_mm=-1; wx.rain_pct=-1;
      wx.sunrise=wx.sunset=wx.sunrise_next=wx.updated=-1; wx.n_hours=wx.n_days=0;
    }
  }
  if(getenv("BUREAU_WX")){ int d=1; sscanf(getenv("BUREAU_WX"),"%d,%d",&wx.code,&d); wx.is_day=d; }
  if(strcmp(wxd,"none")) ui_set_weather(&wx);
  ui_stats_t s={.cpu_load=23.4,.cpu_temp=54,.ram_used_mb=14540,.ram_total_mb=32768,.ram_pct=44.4,
                .gpu_load=61,.gpu_temp=62,.vram_used_mb=3100,.vram_total_mb=8192,
                .net_down_kbps=2311.9,.net_up_kbps=120.4,.disk_used_gb=412.3,.disk_total_gb=953.8};
  if(!strcmp(st,"busy")){ s.cpu_load=96; s.cpu_temp=88; s.ram_pct=84; s.ram_used_mb=27525; }
  if(!strcmp(st,"notemp")){ s.cpu_temp=-1; s.gpu_temp=-1; }
  ui_media_t m={.playing=true,.title="Midnight City",.artist="M83",.position_s=73,.duration_s=243,.has_accent=true,.accent=0xE0603A};
  if(!strcmp(st,"paused")) m.playing=false;
  if(!strcmp(st,"extreme")){
    s=(ui_stats_t){.cpu_load=100,.cpu_temp=105,.ram_used_mb=32768,.ram_total_mb=32768,.ram_pct=100,.gpu_load=100,.gpu_temp=105,
      .vram_used_mb=24576,.vram_total_mb=24576,.net_down_kbps=9999000,.net_up_kbps=0,.disk_used_gb=0,.disk_total_gb=953.8};
    m.title = "A Really Quite Extraordinarily Long Song Title That Goes On And On (Live at Wembley)";
    m.artist = "The London Symphony Orchestra and the Choir of King's College";
    m.position_s=3601; m.duration_s=4500;
  }
  if(getenv("BUREAU_ACCENT")){ m.accent=strtoul(getenv("BUREAU_ACCENT"),NULL,16); m.has_accent=m.accent!=0; }
  m.volume=-1;
  if(getenv("BUREAU_SEEK")) m.can_seek=atoi(getenv("BUREAU_SEEK"))!=0;
  if(getenv("BUREAU_VOLUME")){ m.can_volume=true; m.volume=atoi(getenv("BUREAU_VOLUME")); }
  static ui_transit_t tr={.n_lines=4,.lines={{"1",UI_LINE_NORMAL},{"2",UI_LINE_ALERT,"Service disruption between Berri-UQAM and Côte-Vertu. Service is expected to resume around 8:45."},{"4",UI_LINE_NORMAL},{"5",UI_LINE_NORMAL}},
    .n_deps=4,.deps={{"24","Sherbrooke O",{3,12,25},3},{"105","Sherbrooke O",{0,14},2},{"80","Du Parc N",{7},1},{"165","Côte-des-Neiges",{0},0}}};
  if(online) ui_set_transit(&tr);
  static ui_github_t gh={.user="octocat",.total=1284,.streak=12,.n_weeks=20,.prs=3,.reviews=1,.issues=5,
    .n_ci=3,.ci={{"bureau",UI_CI_SUCCESS},{"website",UI_CI_RUNNING},{"dotfiles",UI_CI_FAILURE}}};
  for(int w=0;w<20;w++){ gh.days[w]=w==19?2:7; for(int d=0;d<7;d++){ int v=(w*7+d)*2654435761u>>28; gh.level[w][d]=(d==0||d==6)?(v>12):(v<3?0:v<7?1:v<10?2:v<13?3:4); } }
  static ui_light_t li[UI_MAX_LIGHTS];
  li[0]=LT("desk","Desk lamp",false,1,80,UI_LINK_OK,false); li[1]=LT("strip","TV strip",false,0,45,UI_LINK_OK,false);
  li[2]=LT("bed","Bedroom",false,1,-1,UI_LINK_OK,false); li[3]=LT("hall","Hallway",false,-1,-1,UI_LINK_OK,true);
  li[4]=LT("movie","Movie time",true,-1,-1,UI_LINK_OK,false);
  // BUREAU_LIGHTS=link: the TV strip isn't responding, the bedroom light is being looked for; the
  // hallway stays an Apple light ("Unverifiable").
  int n_li=5;
  const char*lv=getenv("BUREAU_LIGHTS"); if(!lv) lv="";
  if(!strcmp(lv,"none")) n_li=0;
  if(!strcmp(lv,"link3")) n_li=3;
  if(!strcmp(lv,"onoff3")){ n_li=3; li[2]=li[3]; }
  if(!strncmp(lv,"color",5)){
    li[0].can_color=true; li[0].color=0xFF7A00;
    LS(&li[0],"s1a2b3c","Sunrise"); LS(&li[0],"s2b3c4d","Reading"); LS(&li[0],"s3c4d5e","Candlelight");
    LS(&li[0],"s4d5e6f","Aurora"); LS(&li[0],"s5e6f70","Slow sunset by the lake"); LS(&li[0],"s6f7081","Party");
    li[1].can_color=true; li[1].kelvin=2700; li[1].on=1;
    li[3]=li[4]; n_li=4;  // desk, strip, bedroom and an Apple scene
  }
  if(!strncmp(lv,"color6",6)){  // "color6link": the same with the TV strip and bedroom light away
    li[1].on=0;
    li[3]=LT("ceiling","Ceiling",false,1,60,UI_LINK_OK,false); li[3].can_color=true; li[3].color=0x2457FF;
    li[4]=LT("shelf","Shelf",false,0,30,UI_LINK_OK,false); li[4].can_color=true;  // colour not reported yet
    li[5]=LT("hall","Hallway",false,-1,-1,UI_LINK_OK,true); n_li=6;
  }
  if(!strcmp(lv,"color8")){
    static const char*const long8[8]={"Northern lights dancing","Slow sunset by the lake","Rainbow over the meadow",
      "Deep ocean blue current","Forest morning sunbeams","Cosy fireplace evenings","Midnight city neon glow","WWWWWWWWWWWWWWWWWWWWWWW"};
    li[0].n_scenes=0; li[0].color=0x8C3CFF;
    for(int k=0;k<8;k++){ char id[3]={'s',(char)('1'+k),0}; LS(&li[0],id,long8[k]); }
  }
  if(strstr(lv,"link")){
    li[1].on=li[1].brightness=-1; li[1].link=UI_LINK_UNREACHABLE;
    li[2].on=li[2].brightness=-1; li[2].link=UI_LINK_SEARCHING; }
  // BUREAU_BLE=1: the TV strip and the bedroom light are reached over the computer's Bluetooth
  // (`via`), so a light that isn't responding names Bluetooth, not LAN Control.
  if(getenv("BUREAU_BLE")){ li[1].bluetooth=li[2].bluetooth=true; }
  if(online){ ui_set_github(&gh); ui_set_lights(li,n_li); }
  // Dates line up with the days left, counted from today.
  static ui_countdown_t cd[]={{"Invoice due",0},{"Dentist",1},{"Client launch, phase 2",3},
    {"Portfolio review",12},{"Mum's birthday",43},{"Conference talk",67}};
  // BUREAU_AGENDA=long: three events today and tomorrow with very long titles (Standby's morning card).
  if(getenv("BUREAU_AGENDA") && !strcmp(getenv("BUREAU_AGENDA"),"long")){
    strcpy(cd[0].title,"Quarterly business review with the whole regional team"); cd[0].days=0;
    strcpy(cd[1].title,"Rendez-vous chez l'ostéopathe et la kinésithérapeute"); cd[1].days=0;
    strcpy(cd[2].title,"WWWWWWWWWWWWWWWWWWWWWWWWWWWWWW"); cd[2].days=1; }
  for(int i=0;i<6;i++){ time_t t=time(NULL)+cd[i].days*86400; struct tm tm; localtime_r(&t,&tm); cd[i].month=tm.tm_mon+1; cd[i].day=tm.tm_mday; }
  static ui_site_t si[]={{"Client A",true,UI_SITE_UP,182},{"Client B shop",true,UI_SITE_UP,640},{"Portfolio",false,UI_SITE_DOWN,10004},{"Staging",true,UI_SITE_UP,95}};
  const char*sites=getenv("BUREAU_SITES");
  if(sites && !strcmp(sites,"failed")) si[3]=(ui_site_t){"Staging",false,UI_SITE_ERROR,10002};
  if(sites && !strcmp(sites,"checkfailed")){ si[2]=(ui_site_t){"Portfolio",false,UI_SITE_ERROR,10004}; si[3]=(ui_site_t){"Staging",false,UI_SITE_ERROR,31}; }
  if(online){ ui_set_countdowns(cd,6); ui_set_sites(si,4); }
  if(online && (!getenv("BUREAU_ART") || atoi(getenv("BUREAU_ART")))){
    // A made-up cover: a sunset gradient with a sun (200 px, or 352 with BUREAU_ART=352).
    static uint16_t art[352*352];
    int A=getenv("BUREAU_ART") && atoi(getenv("BUREAU_ART"))==352 ? 352 : 200;
    for(int y=0;y<A;y++) for(int x=0;x<A;x++){
      int r=40+y*215/A, g=20+y*110/A, b=120-y*60/A;
      int dx=x-A/2, dy=y-A*118/200; if(dx*dx+dy*dy<(A*38/200)*(A*38/200)){ r=255; g=215; b=120; }
      if(y>A*150/200){ r=20+(x*7+y*13)%24; g=18; b=44; }
      art[y*A+x]=(uint16_t)(((r>>3)<<11)|((g>>2)<<5)|(b>>3)); }
    ui_set_album_art((const uint8_t*)art,A,A);
  }
  if(online){
    // A minute of history, so the chart has something to show.
    for(int i=0;i<60;i++){ ui_stats_t h=s; h.cpu_load=fmaxf(2,s.cpu_load+18*sinf(i/5.0f)+7*sinf(i*1.7f));
      h.gpu_load=s.gpu_load+12*sinf(i/8.0f+1); h.ram_pct=s.ram_pct+i/20.0f-3; ui_set_stats(&h); }
    ui_set_stats(&s);
    // Idle: nothing playing (with BUREAU_VOLUME, the computer's volume is still known).
    ui_media_t none={.playing=false,.volume=m.volume,.can_volume=m.can_volume};
    ui_set_media(strcmp(st,"idle") ? &m : m.can_volume ? &none : NULL);
  }
  if(!strcmp(st,"stale")){ online=false; run(150); run(24000); }
  static const char*const tabs[]={"home","system","music","shortcuts","lights","shopping","transit","agenda","github","claude","weather","settings"};
  const char*cl=getenv("BUREAU_CLAUDE"); if(!cl && !strcmp(tabarg,"claude")) cl="mixed";
  if(cl) ui_set_capabilities(caps|CAP_CLAUDE);
  int boot_objs=ui_obj_count();  // pages are built when first opened: only Home so far
  int shown_tab=0;
  for(int i=0;i<UI_TAB_COUNT;i++) if(!strcmp(tabarg,tabs[i])){ ui_show_tab(i); shown_tab=i; }
  if(!strcmp(tabarg,"perf")){ ui_show_tab(UI_TAB_SYSTEM); shown_tab=UI_TAB_SYSTEM; }
  if(cl && online){
    static ui_claude_t c; memset(&c,0,sizeof c);
    ui_claude_window_t w5={true,42,2*3600+10*60}, w7={true,18,4*86400+15*3600};
    if(strcmp(cl,"none") && strcmp(cl,"nousage")){ c.five_hour=w5; c.seven_day=w7; c.usage_known=true; c.age_s=35;
      c.model_week=(ui_claude_window_t){true,3,4*86400+15*3600}; strcpy(c.model_label,"Fable"); }  // as omp reports it
    // Sessions are Claude Code's unless named otherwise; "mixed" and "question" have omp ones too.
    #define SES(i_,id_,pr_,st_,de_,age_) do{ ui_claude_session_t*x=&c.sessions[i_]; strcpy(x->id,id_); strcpy(x->project,pr_); strcpy(x->agent,"Claude"); x->state=st_; strcpy(x->detail,de_); x->age_s=age_; }while(0)
    // "working": usage as Claude Code's status line gives it (no per-model limit: two meters).
    if(!strcmp(cl,"working")){ SES(0,"77b0e1d2","website",UI_CLAUDE_WORKING,"",81); c.n_sessions=1;
      c.model_week=(ui_claude_window_t){false,0,-1}; c.model_label[0]=0; }
    if(!strcmp(cl,"permission")){ SES(0,"3f2a91c0","bureau",UI_CLAUDE_PERMISSION,"Bash",4); SES(1,"77b0e1d2","website",UI_CLAUDE_WORKING,"",81); c.n_sessions=2; }
    if(!strcmp(cl,"question")){ SES(0,"3f2a91c0","bureau",UI_CLAUDE_PERMISSION,"Bash",4); SES(1,"a0c4e9f1","dotfiles",UI_CLAUDE_QUESTION,"",37);
      SES(2,"77b0e1d2","website",UI_CLAUDE_INPUT,"",81); c.n_sessions=3; strcpy(c.sessions[1].agent,"omp"); }
    if(!strcmp(cl,"question1")){ SES(0,"a0c4e9f1","dotfiles",UI_CLAUDE_QUESTION,"",37); SES(1,"77b0e1d2","website",UI_CLAUDE_WORKING,"",81); c.n_sessions=2; }
    if(!strcmp(cl,"input")){ SES(0,"3f2a91c0","bureau",UI_CLAUDE_INPUT,"",95); SES(1,"77b0e1d2","website",UI_CLAUDE_WORKING,"",81); c.n_sessions=2; }
    if(!strcmp(cl,"mixed")||!strcmp(cl,"nousage")){ SES(0,"3f2a91c0","bureau",UI_CLAUDE_PERMISSION,"Bash",4); SES(1,"a0c4e9f1","dotfiles",UI_CLAUDE_INPUT,"",192);
      SES(2,"77b0e1d2","website",UI_CLAUDE_WORKING,"",81); SES(3,"5d6e7f80","notes",UI_CLAUDE_DONE,"",420); c.n_sessions=4;
      strcpy(c.sessions[1].agent,"omp"); strcpy(c.sessions[3].agent,"omp"); }
    if(!strcmp(cl,"stale")){ c.age_s=25*60; c.seven_day.known=false; c.seven_day.resets_in_s=-1; SES(0,"77b0e1d2","website",UI_CLAUDE_WORKING,"",81); c.n_sessions=1; }
    if(!strcmp(cl,"four")){ c.five_hour.pct=87; c.seven_day.pct=97; c.five_hour.resets_in_s=40*60; c.model_week.pct=100;
      strcpy(c.model_label,"WWWWWWWWWWWWWWW");
      SES(0,"3f2a91c0","infrastructure-terraform-modu",UI_CLAUDE_PERMISSION,"mcp__github__create_pul",4000);
      SES(1,"a0c4e9f1","une-application-tres-longue-x",UI_CLAUDE_INPUT,"",7300);
      SES(2,"77b0e1d2","WWWWWWWWWWWWWWWWWWWWWWWWWWWWWWW",UI_CLAUDE_WORKING,"",100000);
      SES(3,"5d6e7f80","",UI_CLAUDE_DONE,"",-1); c.n_sessions=4;
      strcpy(c.sessions[0].agent,"WWWWWWWWWWWWWWW");  // the longest agent name (15 bytes)...
      c.sessions[3].agent[0]=0; }                     // ...and none (an older companion)
    ui_set_claude(&c);
    // BUREAU_CLAUDE_SEQ: 3 s later the same message again (no second toast), "new" a second
    // session that starts waiting for approval (a toast for it), "away" the computer leaves.
    const char*seq=getenv("BUREAU_CLAUDE_SEQ");
    if(seq){ run(300);
      if(!strcmp(seq,"new")){ c.sessions[c.n_sessions-1]=(ui_claude_session_t){.id="99aa88bb",.project="api",.agent="Claude",.state=UI_CLAUDE_PERMISSION,.detail="Edit",.age_s=1}; }
      if(!strcmp(seq,"away")) online=false; else ui_set_claude(&c); }
  }
  run(200);
  { int sx,sy; extern int sim_setup_tab(const char*,int*,int*);  // Wi-Fi / pairing screens (sim_net.c)
    if(sim_setup_tab(tabarg,&sx,&sy)){ run(80); if(sx>=0){ tap_x=sx; tap_y=sy; tap_down=true; run(10); tap_down=false; run(60); } } }
  if(!strncmp(tabarg,"settings-",9) && sim_rail_y(tabarg+9)>=0 && strcmp(tabarg,"settings-wifi") && strcmp(tabarg,"settings-pc")){
    ui_show_tab(UI_TAB_SETTINGS); run(60); tap_x=120; tap_y=sim_rail_y(tabarg+9); tap_down=true; run(10); tap_down=false; run(60); }
  if(!strcmp(tabarg,"selftest")){ extern void ui_selftest_open(void); ui_show_tab(UI_TAB_SETTINGS); run(60); ui_selftest_open(); run(60); }
  if(!strcmp(tabarg,"perf")){ tap_x=800-16-60; tap_y=32; tap_down=true; run(10); tap_down=false; run(60); }
  if(!strcmp(tabarg,"apps")){ ui_show_launcher(true); run(60); }
  if(getenv("BUREAU_AGE")) run(atoi(getenv("BUREAU_AGE"))*100);  // seconds with no message before Standby opens
  if(!strcmp(tabarg,"ambient")){ tap_x=120; tap_y=120; tap_down=true; run(90); tap_down=false; run(30); }
  { lv_obj_t*scr=lv_screen_active();
    printf("objects: at boot %d, home page %d, %s page %d, top layer %d, whole screen %d\n",boot_objs,ui_page_obj_count(UI_TAB_HOME),
           tabs[shown_tab],ui_page_obj_count(shown_tab),count_objs(lv_layer_top())-1,count_objs(scr)); }
  // BUREAU_SEQ="music,lights,off,aurora,on,home": then do these in order, 0.6 s apart: open a tab
  // (its name), "apps" / "close" (the sheet), a theme name, "off" / "on" (the computer
  // leaves / comes back and sends everything again), "tap:x:y", "wait:s", "lit", "ms:N", "focus:N", "tapq:x:y" (a tap,
  // no wait after; see the loop), "colors:N" (light N's colour sheet, as if its colour button were tapped),
  // "shows:RRGGBB" / "white:K" (the companion reports the first light showing that colour / white).
  // Then prints every page's
  // object count ("-" = not built). For memory checks (SIM_ASAN=1) and object counts.
  if(getenv("BUREAU_SEQ")){
    char seq[512]; snprintf(seq,sizeof seq,"%s",getenv("BUREAU_SEQ"));
    for(char*tk=strtok(seq,","); tk; tk=strtok(NULL,",")){
      int x,y;
      for(int i=0;i<UI_TAB_COUNT;i++) if(!strcmp(tk,tabs[i])){ ui_show_tab(i); shown_tab=i; }
      if(!strcmp(tk,"apps")) ui_show_launcher(true);
      if(!strcmp(tk,"close")) ui_show_launcher(false);
      if(!strcmp(tk,"midnight")) ui_set_theme(0);
      if(!strcmp(tk,"aurora")) ui_set_theme(1);
      if(!strcmp(tk,"frost")) ui_set_theme(2);
      if(!strcmp(tk,"off")) online=false;
      if(!strcmp(tk,"on")){ online=true; run(110);  // the 1 s tick notices, then the companion says hello
        ui_set_capabilities(caps|(cl?CAP_CLAUDE:0)); ui_set_shortcuts(sc,6); ui_set_transit(&tr); ui_set_github(&gh);
        ui_set_lights(li,n_li); ui_set_countdowns(cd,6); ui_set_sites(si,4); ui_set_stats(&s); ui_set_media(&m); }
      if(sscanf(tk,"tap:%d:%d",&x,&y)==2){ tap_x=x; tap_y=y; tap_down=true; run(10); tap_down=false; }
      if(sscanf(tk,"wait:%d",&x)==1) run(x*100);
      // "lit": the companion reports the TV strip on (80 %), and the image is taken 250 ms later,
      // mid warm-up. "ms:N": N ms pass. Neither waits the usual 0.6 s afterwards.
      if(!strcmp(tk,"lit")){ li[1].on=1; li[1].brightness=80; li[1].link=UI_LINK_OK; ui_set_lights(li,n_li); run(25); continue; }
      if(sscanf(tk,"colors:%d",&x)==1){ extern void ui_lights_colors(int); ui_lights_colors(x); }
      { unsigned u; if(sscanf(tk,"shows:%x",&u)==1){ li[0].on=1; li[0].color=(int32_t)(u&0xFFFFFF); li[0].kelvin=-1; ui_set_lights(li,n_li); } }
      if(sscanf(tk,"white:%d",&x)==1){ li[0].on=1; li[0].color=-1; li[0].kelvin=x; ui_set_lights(li,n_li); }
      if(sscanf(tk,"ms:%d",&x)==1){ run(x/10); continue; }
      if(sscanf(tk,"focus:%d",&x)==1){ extern void ui_focus_start(int); ui_focus_start(x); run(5); continue; }  // a focus session of x min
      if(sscanf(tk,"tapq:%d:%d",&x,&y)==2){ tap_x=x; tap_y=y; tap_down=true; run(10); tap_down=false; run(1); continue; }
      run(60);
    }
    printf("pages:");
    for(int i=0;i<UI_TAB_COUNT;i++){ int n=ui_page_obj_count(i); if(n<0) printf(" %s -",tabs[i]); else printf(" %s %d",tabs[i],n); }
    printf(", whole screen %d\n",ui_obj_count());
  }
  if(getenv("BUREAU_WAIT")){ long f0=sim_flushes; run(atoi(getenv("BUREAU_WAIT"))*100);
    if(getenv("BUREAU_IDLE_OFF")) printf("drawn while waiting: %ld areas\n",sim_flushes-f0); }
  // BUREAU_SCROLL=9999: the first scrolling list that has more below (top layer first, then the
  // screen) jumps that far down (clamped), e.g. to see the end of a Settings section.
  if(getenv("BUREAU_SCROLL")){ lv_obj_t*found=NULL; lv_obj_t*roots[2]={lv_layer_top(),lv_screen_active()};
    for(int r=0;r<2&&!found;r++){ lv_obj_t*stack[512]; int n=0; stack[n++]=roots[r];
      while(n&&!found){ lv_obj_t*o=stack[--n]; if(lv_obj_is_visible(o)&&lv_obj_has_flag(o,LV_OBJ_FLAG_SCROLLABLE)&&lv_obj_get_scroll_bottom(o)>0&&o!=roots[r]) found=o;
        for(int i=(int)lv_obj_get_child_count(o)-1;i>=0&&n<512;i--) stack[n++]=lv_obj_get_child(o,i); } }
    if(found){ int32_t y=atoi(getenv("BUREAU_SCROLL")), max=lv_obj_get_scroll_y(found)+lv_obj_get_scroll_bottom(found);
      lv_obj_scroll_to_y(found,y<max?y:max,LV_ANIM_OFF); run(30); } }
  if(getenv("BUREAU_TAP") && sscanf(getenv("BUREAU_TAP"),"%d,%d",&tap_x,&tap_y)==2){ tap_down=true; run(10); tap_down=false; run(80); }
  if(getenv("BUREAU_RESULT")){
    char kind[16]="",id[48]="",err[41]=""; int ok=1;
    if(sscanf(getenv("BUREAU_RESULT"),"%15[^,],%47[^,],%d,%40[^\n]",kind,id,&ok,err)>=3){
      ui_action_result_t r={.kind=!strcmp(kind,"media")?UI_ACT_MEDIA:!strcmp(kind,"light")?UI_ACT_LIGHT:UI_ACT_SHORTCUT,.ok=ok!=0};
      snprintf(r.id,sizeof r.id,"%s",id); snprintf(r.error,sizeof r.error,"%s",err);
      ui_action_result(&r); run(30); } }
  if(getenv("BUREAU_PRESS") && sscanf(getenv("BUREAU_PRESS"),"%d,%d",&tap_x,&tap_y)==2){ tap_down=true; run(15); }
  { int x0,y0,x1,y1;
    if(getenv("BUREAU_DRAG") && sscanf(getenv("BUREAU_DRAG"),"%d,%d,%d,%d",&x0,&y0,&x1,&y1)==4){
      tap_x=x0; tap_y=y0; tap_down=true; run(5);
      for(int k=1;k<=12;k++){ tap_x=x0+(x1-x0)*k/12; tap_y=y0+(y1-y0)*k/12; run(3); }
      run(10);
      if(getenv("BUREAU_DRAG_UP") && atoi(getenv("BUREAU_DRAG_UP"))){ tap_down=false; run(30); } } }
  if(getenv("BUREAU_AFTER")) run(atoi(getenv("BUREAU_AFTER"))*100);  // seconds after the drag, no new messages
  if(getenv("BUREAU_UPDATE")){ ui_show_update(atoi(getenv("BUREAU_UPDATE"))); run(20); }
  if(!strcmp(st,"watch")){  // stay on this tab and record 8 seconds
    char prefix[400]; snprintf(prefix,sizeof prefix,"%.*s",(int)(strlen(argv[1])-4),argv[1]); frames=prefix;
    if(getenv("BUREAU_NEXT")){  // a new track after 2 s, then pause after 5 s
      run(200); ui_media_t n2={.playing=true,.title="Wait",.artist="M83",.position_s=0,.duration_s=341,.has_accent=true,.accent=0x3A9BD9};
      if(getenv("BUREAU_NEXT_ACCENT")) n2.accent=strtoul(getenv("BUREAU_NEXT_ACCENT"),NULL,16);  // the new track's colour
      ui_set_media(&n2); run(300); n2.playing=false; n2.position_s=5; ui_set_media(&n2); run(300); return 0; }
    run(800); return 0;
  }
  if(!strcmp(st,"tour")){
    char prefix[400]; snprintf(prefix,sizeof prefix,"%.*s",(int)(strlen(argv[1])-4),argv[1]); frames=prefix;
    run(60);
    for(int tab=1;tab<=UI_TAB_COUNT;tab++){
      ui_show_tab(tab%UI_TAB_COUNT);
      for(int k=0;k<3;k++){ s.cpu_load=20+(tab*37+k*23)%60; s.gpu_load=30+(tab*17+k*41)%60; ui_set_stats(&s); run(50); }
    }
    return 0;
  }
  dump(argv[1]);
  return 0;}
