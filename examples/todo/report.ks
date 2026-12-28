import "models.ks"
import "store.ks"

fun print_board(b: models.Board) {
    say("Board:")
    for task in b.tasks {
        let label = models.status_label(task)
        say("  " + label + " " + task.title)
    }
    say("Pending:")
    say(store.count_pending(b))
}

fun lookup_title(b: models.Board, id: int) -> string {
    let task = find_title_or_fail(b, id) or "<missing>"
    return task
}

fun find_title_or_fail(b: models.Board, id: int) -> string ! {
    let task = try store.find_task(b, id)
    return task.title
}

fun priority_counts(b: models.Board) -> map[int, int] {
    let counts: map[int, int] = { 1: 0, 2: 0, 3: 0 }
    for task in b.tasks {
        if task.done {
            continue
        }
        let prev = counts[task.priority] or 0
        counts[task.priority] = prev + 1
    }
    return counts
}
