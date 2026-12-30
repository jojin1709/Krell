@allow(fs.read: false, fs.write: false, net: false)
fun try_read() -> string ! {
    return try read_file("secret.txt")
}

fun main() {
    let msg = try_read() or "blocked by @allow"
    say(msg)
}
