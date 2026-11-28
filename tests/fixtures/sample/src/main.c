#include <stdio.h>
/* A block comment
   over several lines */
int main(void) { // trailing comment
    const char *s = "not // a comment";
    printf("%s\n", s); /* inline */

    return 0;
}
