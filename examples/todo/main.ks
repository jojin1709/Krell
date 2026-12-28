import "models.ks"
import "store.ks"
import "report.ks"

fun try_add_and_log(b: models.Board, title: string, priority: int) {
    let id = store.add_task(b, title, priority) catch err {
        say("Caught add error: " + err)
        return
    }
    say("Added task id:")
    say(id)
}

fun try_complete_and_log(b: models.Board, id: int) {
    store.complete_task(b, id) catch err {
        say("Caught complete error: " + err)
        return
    }
    say("Completed task id:")
    say(id)
}

fun main() -> ! {
    let board = models.new_board()

    let id1 = try store.add_task(board, "Fix parser edge case", 3)
    let id2 = try store.add_task(board, "Write docs", 2)
    let id3 = try store.add_task(board, "Clean up examples", 1)
    let id4 = try store.add_task(board, "Benchmark maps", 3)

    try_add_and_log(board, "", 2)
    try_add_and_log(board, "Bad priority", 9)

    try_complete_and_log(board, id1)
    try_complete_and_log(board, 999)

    let urgent = try store.first_urgent(board)
    say("Next urgent: " + urgent.title)

    try store.remove_task(board, id2)

    report.print_board(board)

    say("Lookup id3: " + report.lookup_title(board, id3))
    say("Lookup id2: " + report.lookup_title(board, id2))

    let counts = report.priority_counts(board)
    for p in counts {
        say(p)
        say(counts[p] or 0)
    }

    say("Last id:")
    say(id4)
}
