fun main() -> ! {
    let cfg = json_object()
    try json_set(cfg, "host", json_from_str("localhost"))
    try json_set(cfg, "port", json_from_int(8080))
    try json_set(cfg, "greeting", json_from_str("നമസ്കാരം"))

    let text = json_stringify(cfg)
    let parsed = try json_parse(text)
    let host = try json_as_string(try json_get(parsed, "host"))
    let port = try json_as_int(try json_get(parsed, "port"))
    let greeting = try json_as_string(try json_get(parsed, "greeting"))

    say(greeting + " — " + host + ":" + str(port))
}
