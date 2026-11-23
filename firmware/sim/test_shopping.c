// Tests for the shopping list (main/shopping.c). Run by build.sh; needs no board.
#include <assert.h>
#include <stdio.h>
#include <string.h>
#include "shopping.h"
static char saved[4096]; static size_t saved_len;
size_t shop_store_load(char*b,size_t cap){ memcpy(b,saved,saved_len); return saved_len; }
void shop_store_save(const char*b,size_t len){ memcpy(saved,b,len); saved_len=len; }
int main(void){
  shopping_init(); assert(shopping_count()==0);
  assert(!shopping_add("")); assert(!shopping_add("   \t ")); assert(!shopping_add(NULL));
  assert(shopping_add("  Milk \n")); assert(!strcmp(shopping_item(0)->text,"Milk"));
  assert(shopping_add("a\tb\x01" "c")); assert(!strcmp(shopping_item(1)->text,"a b c"));
  // 30 two-byte characters = 60 bytes: must be cut to 46 bytes (23 characters), not 47.
  char longtxt[128]=""; for(int i=0;i<30;i++) strcat(longtxt,"é");
  assert(shopping_add(longtxt)); assert(strlen(shopping_item(2)->text)==46);
  assert(shopping_toggle(shopping_item(1)->id)); assert(shopping_item(1)->done);
  assert(!shopping_toggle(999)); assert(!shopping_remove(999));
  // reload from what was saved
  shopping_init(); assert(shopping_count()==3); assert(shopping_item(1)->done && !shopping_item(0)->done);
  assert(!strcmp(shopping_item(0)->text,"Milk")); assert(strlen(shopping_item(2)->text)==46);
  assert(shopping_clear_done()); assert(shopping_count()==2); assert(!shopping_clear_done());
  assert(shopping_remove(shopping_item(0)->id)); assert(shopping_count()==1);
  while(shopping_add("x")) {}
  assert(shopping_count()==SHOP_MAX_ITEMS);
  shopping_init(); assert(shopping_count()==SHOP_MAX_ITEMS);
  puts("shopping list tests passed"); return 0; }
