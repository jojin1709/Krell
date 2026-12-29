struct Vec2 {
    x: int,
    y: int,
}

fun add(a: int, b: int) -> int {
    return a + b
}

fun scale(v: Vec2, k: int) -> Vec2 {
    return Vec2 { x: v.x * k, y: v.y * k }
}
