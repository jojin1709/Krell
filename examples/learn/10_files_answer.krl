fun main() -> ! {
    let path = "krell_learn_log.txt"
    try write_file(path, "line 1\n")
    try append_file(path, "line 2\n")
    say(try read_file(path))
    try delete_file(path)
}
