// The three libc calls that Lua 5.4.8 needs and wasi-libc lacks (survey.sh, lua_shim).
#include <errno.h>
#include <stdio.h>

FILE *tmpfile(void) { errno = ENOSYS; return 0; }
char *tmpnam(char *s) { (void)s; return 0; }
int system(const char *s) { if (!s) return 0; errno = ENOSYS; return -1; }
