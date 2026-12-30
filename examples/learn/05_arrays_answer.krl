fun main() {
    let names = ["Ada", "Linus"]
    push(names, "Grace")
    for name in names {
        say(f"hi {name}")
    }
    say(len(names))
}
