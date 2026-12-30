fun main() {
    var big = ""
    var i = 0
    while (i < 5000) {
        big = big + "row,val\n"
        i = i + 1
    }
    let rows = csv_parse(big)
    say(len(rows))
}
