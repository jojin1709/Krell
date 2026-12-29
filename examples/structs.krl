struct Point {
    x: int,
    y: int,
    label: string,
}

fun move_point(p: Point, dx: int, dy: int) {
    p.x = p.x + dx
    p.y = p.y + dy
}

fun main() {
    let origin = Point { label: "origin", y: 0, x: 0 }
    let same = origin
    move_point(same, 3, 4)

    say(origin.label)
    say(origin.x)
    say(origin.y)
    say(origin)
}
