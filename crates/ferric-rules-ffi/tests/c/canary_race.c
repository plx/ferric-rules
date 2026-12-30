/* Two threads count without synchronization: ThreadSanitizer must notice. */
#include <pthread.h>
#include <stdio.h>

#include "ferric.h"

static int count;

static void *count_up(void *engine) {
    for (int i = 0; i < 10000; i++) {
        count++;
    }
    ferric_engine_clear_error(engine);
    return NULL;
}

int main(void) {
    struct FerricEngine *engine = ferric_engine_new();
    pthread_t thread;
    if (pthread_create(&thread, NULL, count_up, engine) != 0) {
        return 1;
    }
    count_up(engine);
    pthread_join(thread, NULL);
    ferric_engine_free(engine);
    return printf("%d\n", count) < 0;
}
