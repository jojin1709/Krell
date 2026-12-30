fun main() {
    let scores = { "alice": 10, "bob": 20 }
    scores["carol"] = 30
    say(f"players = {len(scores)}")
    say(scores["bob"] or 0)
    say(scores["missing"] or -1)
}
