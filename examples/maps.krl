fun main() {
    let scores = { "alice": 10, "bob": 20 }
    scores["carol"] = 30
    scores["alice"] = 15

    say(len(scores))
    say(has(scores, "bob"))
    say(scores)

    let bob = scores["bob"] or 0
    let missing = scores["dave"] or -1
    say(bob)
    say(missing)

    for name in scores {
        say(name)
    }

    let ks = keys(scores)
    say(ks)

    let removed = remove(scores, "bob")
    say(removed)
    say(len(scores))
}
