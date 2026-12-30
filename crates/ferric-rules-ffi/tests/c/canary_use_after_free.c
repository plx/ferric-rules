/* Reads an engine value after Rust freed it. */
#include "ferric.h"
#include <stdio.h>

int main(void) {
    struct FerricValue value = ferric_value_string("text");
    char *text = value.string_ptr;
    ferric_value_free(&value);
    return printf("%c\n", text[0]) < 0;
}
