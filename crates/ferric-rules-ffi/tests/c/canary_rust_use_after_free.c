/* Lets Rust read an engine that it freed, which only instrumented Rust notices. */
#include "ferric.h"

int main(void) {
    struct FerricEngine *engine = ferric_engine_new();
    ferric_engine_free(engine);
    uintptr_t count;
    return ferric_engine_fact_count(engine, &count) != FERRIC_ERROR_OK;
}
