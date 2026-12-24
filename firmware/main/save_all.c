#include "ui.h"

#include "pair.h"
#include "saver.h"
#include "settings.h"
#include "shopping.h"

// The display lock covers edits and the synchronous fallback when there was no memory for
// a saver entry. Try every owner even when one of them will have to refuse the restart.
const char *ui_save_all(void)
{
    bool settings = settings_retry_direct();
    bool shopping = shop_store_retry_direct();
    pair_retry_direct();  // logged, never a reason to refuse the restart (pair.c)
    const char *pending = saver_flush_all();
    if (!settings) return "the board's settings";
    if (pending) return pending;
    return shopping ? NULL : "the shopping list";
}
