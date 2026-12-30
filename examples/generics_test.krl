fun id[T](x: T) -> T {
    return x
}

fun first[A, B](a: A, b: B) -> A {
    return a
}

fun guard[T](x: T, ok: bool) -> T ! {
    if !ok {
        fail "nope"
    }
    return x
}

fun main() -> ! {
    let a = id(42)
    let b = id("krell")
    let c = first(3.5, true)
    let d = try guard(a, true)
    say(f"{a}:{b}:{c}:{d}")
}
