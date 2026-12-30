/* Overflows an int: UndefinedBehaviorSanitizer must notice. */
#include <limits.h>
#include <stdio.h>

int main(int argc, char **argv) {
    (void)argv;
    return printf("%d\n", INT_MAX + argc) < 0;
}
