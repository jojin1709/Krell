// Minimal SQLite FFI wrapper over a tiny C shim (`krell_sqlite_*`).
// See README.md for the C shim that bridges sqlite3's double-pointer out-params
// to Krell's primitive C ABI (`int`, `string`, `ptr`).

extern "C" fun krell_sqlite_open(path: string) -> ptr
extern "C" fun krell_sqlite_is_null(p: ptr) -> bool
extern "C" fun krell_sqlite_exec(db: ptr, sql: string) -> int
extern "C" fun krell_sqlite_prepare(db: ptr, sql: string) -> ptr
extern "C" fun krell_sqlite_step(stmt: ptr) -> int
extern "C" fun krell_sqlite_column_text(stmt: ptr, col: int) -> string
extern "C" fun krell_sqlite_finalize(stmt: ptr)
extern "C" fun krell_sqlite_close(db: ptr)
extern "C" fun krell_sqlite_errmsg(db: ptr) -> string

pub fun open(path: string) -> ptr ! {
    let db = krell_sqlite_open(path)
    if krell_sqlite_is_null(db) {
        fail f"sqlite open failed for '{path}'"
    }
    return db
}

pub fun exec(db: ptr, sql: string) -> ! {
    let rc = krell_sqlite_exec(db, sql)
    if rc != 0 {
        let msg = krell_sqlite_errmsg(db)
        fail f"sqlite exec failed (code {rc}): {msg}"
    }
}

pub fun prepare(db: ptr, sql: string) -> ptr ! {
    let stmt = krell_sqlite_prepare(db, sql)
    if krell_sqlite_is_null(stmt) {
        let msg = krell_sqlite_errmsg(db)
        fail f"sqlite prepare failed: {msg}"
    }
    return stmt
}

// Returns 100 (SQLITE_ROW) when a row is ready, 101 (SQLITE_DONE) when finished.
pub fun step(stmt: ptr, db: ptr) -> int ! {
    let rc = krell_sqlite_step(stmt)
    if rc != 100 && rc != 101 {
        let msg = krell_sqlite_errmsg(db)
        fail f"sqlite step failed (code {rc}): {msg}"
    }
    return rc
}

pub fun column_text(stmt: ptr, col: int) -> string {
    return krell_sqlite_column_text(stmt, col)
}

pub fun finalize(stmt: ptr) {
    krell_sqlite_finalize(stmt)
}

pub fun close(db: ptr) {
    krell_sqlite_close(db)
}
