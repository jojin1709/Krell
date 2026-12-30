@limit(memory: 1MB, steps: 1000)
@allow(fs.read: false, fs.write: false, net: false)
fun safe_sum(n: int) -> int {
    var total = 0
    var i = 1
    while (i <= n) {
        total = total + i
        i = i + 1
    }
    return total
}

fun main() {
    say(safe_sum(10))
}
