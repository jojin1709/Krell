fun positive_only(n: int) -> int ! {
    if (n <= 0) {
        fail "must be positive"
    }
    return n
}

fun main() {
    let x = positive_only(-5) catch err {
        say(f"error: {err}")
        return
    }
    say(x)
}
