// Single-writer SQLite command. One SQL batch on stdin, one atomic image at EOF.
#include "sqlite3.h"
#include <errno.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <fcntl.h>
#include <unistd.h>

#define LIMIT (4 << 20)

static int row(void *unused, int n, char **values, char **names) {
    for (int i = 0; i < n; ++i)
        printf("%s%s", i ? "|" : "", values[i] ? values[i] : "NULL");
    puts("");
    return fflush(stdout) != 0;
}

static int authorize(void *unused, int op, const char *a, const char *b,
                     const char *schema, const char *trigger) {
    return op == SQLITE_ATTACH || op == SQLITE_DETACH ? SQLITE_DENY : SQLITE_OK;
}

// A missing file is a new database. Never treat a read error as an empty image.
static int snapshot(const char *path, unsigned char *buf) {
    int fd = open(path, O_RDONLY);
    if (fd < 0) return errno == ENOENT ? 0 : -1;
    int size = 0, n;
    while ((n = read(fd, buf + size, LIMIT + 1 - size)) > 0) size += n;
    if (close(fd) || n < 0 || size > LIMIT || !size) return -1;
    return size;
}

int main(int argc, char **argv) {
    if (argc != 2) return 2;
    const char *path = argv[1];
    unsigned char *old = malloc(LIMIT + 1), *data = sqlite3_malloc(LIMIT + 1);
    sqlite3 *db = NULL;
    if (!old || !data || sqlite3_open(":memory:", &db)) return 3;
    int len = snapshot(path, old);
    if (len < 0) return 4;
    memcpy(data, old, len);
    if (sqlite3_deserialize(db, "main", data, len, LIMIT, SQLITE_DESERIALIZE_FREEONCLOSE)
        || sqlite3_set_authorizer(db, authorize, NULL)) return 5;
    char sql[4096];
    for (;;) {
        size_t used = 0;
        int c;
        while ((c = getchar()) != EOF && c != '\n') {
            if (!c || used == sizeof sql - 1) return 6;
            sql[used++] = (char)c;
        }
        if (ferror(stdin)) return 8;
        if (c == EOF && !used) break;
        sql[used] = '\0';
        if (sqlite3_exec(db, sql, row, NULL, NULL)) {
            fprintf(stderr, "sqlite: %s\n", sqlite3_errmsg(db));
            return 7;
        }
    }
    if (!sqlite3_get_autocommit(db)) return 8;
    sqlite3_int64 size;
    unsigned char *image = sqlite3_serialize(db, "main", &size, SQLITE_SERIALIZE_NOCOPY);
    if (!image || size <= 0 || size > LIMIT) return 9;
    if (size != len || memcmp(image, old, len)) {
        unsigned char *current = malloc(LIMIT + 1);
        if (!current || snapshot(path, current) != len || memcmp(current, old, len)) {
            fprintf(stderr, "sqlite: stale snapshot\n");
            return 10;
        }
        int fd = open(path, O_WRONLY | O_CREAT | O_TRUNC, 0600);
        if (fd < 0) return 11;
        // A trap discards the pending handle. Normal exit would close it.
        if (write(fd, image, size) != size) __builtin_trap();
        if (close(fd)) return 12;
    }
    return sqlite3_close(db);
}
