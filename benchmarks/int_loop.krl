fun main() {
    var acc = 1
    var i = 0
    while (i < 50000000) {
        acc = acc + 3
        acc = acc - 2
        acc = acc * 1
        i = i + 1
    }
    say(acc)
}
