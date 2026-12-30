# SQLite FFI Example

This example shows how to wrap SQLite in a reusable Krell module using:
- `extern "C"` declarations and opaque `ptr` handles
- `krell.toml` `[link]` configuration
- Explicit `-> T !` error handling with leak-free `finalize`/`close` cleanup

Because SQLite's `sqlite3_open` and `sqlite3_prepare_v2` return handles via C double-pointer (`sqlite3**`) out-parameters, a tiny 30-line C shim bridges them to Krell's primitive C ABI (`int`, `bool`, `string`, `ptr`):

```c
// krell_sqlite_shim.c
#include <sqlite3.h>
#include <stdlib.h>

void* krell_sqlite_open(const char* path) {
    sqlite3* db = NULL;
    if (sqlite3_open(path, &db) != SQLITE_OK) {
        if (db) sqlite3_close(db);
        return NULL;
    }
    return db;
}
int krell_sqlite_is_null(void* p) { return p == NULL; }
int krell_sqlite_exec(void* db, const char* sql) {
    return sqlite3_exec((sqlite3*)db, sql, NULL, NULL, NULL);
}
void* krell_sqlite_prepare(void* db, const char* sql) {
    sqlite3_stmt* stmt = NULL;
    if (sqlite3_prepare_v2((sqlite3*)db, sql, -1, &stmt, NULL) != SQLITE_OK) {
        return NULL;
    }
    return stmt;
}
int krell_sqlite_step(void* stmt) { return sqlite3_step((sqlite3_stmt*)stmt); }
const char* krell_sqlite_column_text(void* stmt, int col) {
    const unsigned char* s = sqlite3_column_text((sqlite3_stmt*)stmt, col);
    return s ? (const char*)s : "";
}
void krell_sqlite_finalize(void* stmt) {
    if (stmt) sqlite3_finalize((sqlite3_stmt*)stmt);
}
void krell_sqlite_close(void* db) {
    if (db) sqlite3_close((sqlite3*)db);
}
const char* krell_sqlite_errmsg(void* db) {
    return db ? sqlite3_errmsg((sqlite3*)db) : "null handle";
}
```

> **Note:** `extern "C"` calls step outside Krell's runtime `@limit` and memory-safety guarantees. Always pair `open`/`close` and `prepare`/`finalize` on both success and `catch` error paths.
