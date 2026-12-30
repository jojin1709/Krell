fun main() {
    let prices = { "apple": 3, "tea": 5 }
    prices["bread"] = 4
    let a = prices["apple"] or 0
    let t = prices["tea"] or 0
    let b = prices["bread"] or 0
    say(f"total = {a + t + b}")
}
