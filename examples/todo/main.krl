import "models.krl"
import "store.krl"
import "report.krl"

fun try_add_and_log(b: models.Board, title: string, priority: int) {
    let id = store.add_task(b, title, priority) catch err {
        say("Caught add error: " + err)
        return
    }
    say("Added task id: " + str(id))
}

fun main() -> ! {
    let board = models.new_board()

    let id1 = try store.add_task(board, "Fix parser edge case", 3)
    let id2 = try store.add_task(board, "Write docs", 2)
    let id3 = try store.add_task(board, "Clean up examples", 1)
    let id4 = try store.add_task(board, "Benchmark maps", 3)

    try_add_and_log(board, "", 2)
    try_add_and_log(board, "Bad priority", 9)

    store.complete_task(board, id1) catch err {
        say("Caught complete error: " + err)
    }
    say("Completed task id: " + str(id1))

    store.complete_task(board, 999) catch err {
        say("Caught complete error: " + err)
    }

    let urgent = try store.first_urgent(board)
    say("Next urgent: " + urgent.title)

    let dropped = try store.remove_task(board, id2)
    say("Removed: " + dropped.title)

    report.print_board(board)

    say("Lookup id3: " + report.lookup_title(board, id3))
    say("Lookup id2: " + report.lookup_title(board, id2))

    let counts = report.priority_counts(board)
    for p in counts {
        say("p" + str(p) + ": " + str(counts[p] or 0))
    }

    say("Last id: " + str(id4))
}
