@allow(fs.read: false)
fun denied_fs() {
    let _f = read_file("virtual/config.txt") catch err {
        say(f"fs_denied={err}")
        return
    }
}

@allow(net: false)
fun denied_net() {
    let _h = http_get("http://mock.local/status") catch err {
        say(f"net_denied={err}")
        return
    }
}

fun main() -> ! {
    mock_fs("virtual/config.txt", "mode=test")
    mock_http("http://mock.local/status", "ok")
    let cfg = try read_file("virtual/config.txt")
    try append_file("virtual/config.txt", "\nready=true")
    let updated = try read_file("virtual/config.txt")
    let res = try http_get("http://mock.local/status")
    say(f"cfg={cfg} updated={updated} res={res}")
    denied_fs()
    denied_net()
    mock_reset()
}
