import "models.ks"

fun add_task(b: models.Board, title: string, priority: int) -> int ! {
    if title == "" {
        fail "task title cannot be empty"
    }
    if priority < 1 {
        fail "priority must be between 1 and 3"
    } else if priority > 3 {
        fail "priority must be between 1 and 3"
    }

    let id = b.next_id
    b.next_id = id + 1

    let idx = len(b.tasks)
    let task = models.Task {
        id: id,
        title: title,
        priority: priority,
        done: false,
    }
    push(b.tasks, task)
    b.by_id[id] = idx
    return id
}

fun find_task(b: models.Board, id: int) -> models.Task ! {
    let idx = try b.by_id[id]
    return b.tasks[idx]
}

fun complete_task(b: models.Board, id: int) -> ! {
    let task = try find_task(b, id)
    task.done = true
}

fun remove_task(b: models.Board, id: int) -> ! {
    if !has(b.by_id, id) {
        fail "task not found"
    }

    let kept: [models.Task] = []
    let new_map: map[int, int] = {}
    for task in b.tasks {
        if task.id == id {
            continue
        }
        new_map[task.id] = len(kept)
        push(kept, task)
    }
    b.tasks = kept
    b.by_id = new_map
}

fun first_urgent(b: models.Board) -> models.Task ! {
    var found = false
    var picked_idx = -1
    var i = 0
    while i < len(b.tasks) {
        let task = b.tasks[i]
        i = i + 1
        if task.done {
            continue
        }
        if task.priority == 3 {
            found = true
            picked_idx = i - 1
            break
        }
    }
    if !found {
        fail "no pending urgent task"
    }
    return b.tasks[picked_idx]
}

fun count_pending(b: models.Board) -> int {
    var count = 0
    for task in b.tasks {
        if task.done {
            continue
        }
        count = count + 1
    }
    return count
}
