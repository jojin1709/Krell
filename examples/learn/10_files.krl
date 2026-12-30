fun main() -> ! {
    let path = "krell_learn_note.txt"
    try write_file(path, "hello from disk")
    let text = try read_file(path)
    say(text)
    try delete_file(path)
}
