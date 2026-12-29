struct Task {
    id: int,
    title: string,
    priority: int,
    done: bool,
}

struct Board {
    tasks: [Task],
    by_id: map[int, int],
    next_id: int,
}

fun new_board() -> Board {
    let tasks: [Task] = []
    let by_id: map[int, int] = {}
    return Board {
        tasks: tasks,
        by_id: by_id,
        next_id: 1,
    }
}

fun status_label(t: Task) -> string {
    if t.done {
        return "[done]"
    } else if t.priority == 3 {
        return "[urgent]"
    } else if t.priority == 2 {
        return "[normal]"
    } else {
        return "[low]"
    }
}
