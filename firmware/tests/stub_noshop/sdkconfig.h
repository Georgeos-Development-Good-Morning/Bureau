// The simulator's sdkconfig with the shopping list turned off (CONFIG_BUREAU_SHOPPING=n), for
// test_routes: the route table must hold up in every build the board can be made in.
#pragma once
#include "../../sim/stub/sdkconfig.h"
#undef CONFIG_BUREAU_SHOPPING
