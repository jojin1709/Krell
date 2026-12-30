struct Point {
    x: int,
    y: int
}

fun main() {
    let p = Point { x: 3, y: 4 }
    p.x = 10
    say(f"({p.x}, {p.y})")
}
