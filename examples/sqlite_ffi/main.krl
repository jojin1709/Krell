import "sqlite.krl" as db

fun main() -> ! {
    let conn = try db.open(":memory:")
    db.exec(conn, "CREATE TABLE notes (id INT, body TEXT); INSERT INTO notes VALUES (1, 'hello krell');") catch err {
        db.close(conn)
        fail err
    }
    let stmt = db.prepare(conn, "SELECT body FROM notes;") catch err {
        db.close(conn)
        fail err
    }
    while true {
        let rc = db.step(stmt, conn) catch err {
            db.finalize(stmt)
            db.close(conn)
            fail err
        }
        if rc == 101 {
            break
        }
        say(db.column_text(stmt, 0))
    }
    db.finalize(stmt)
    db.close(conn)
}
