/* Leaks an engine: LeakSanitizer must see allocations of the Rust side. */
#include "ferric.h"

int main(void) {
    return ferric_engine_new() == NULL;
}
