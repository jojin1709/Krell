fun divide(a: int, b: int) -> int ! {
    if (b == 0) {
        fail "cannot divide by zero"
    }
    return a / b
}

fun main() {
    let ok = divide(20, 4) or 0
    let bad = divide(20, 0) or -1
    say(ok)
    say(bad)
}
