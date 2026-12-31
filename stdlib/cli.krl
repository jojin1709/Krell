// Reusable CLI flag parser for Krell (zero dependencies).
// Usage:
//   import "stdlib/cli.krl" as cli
//   let flags = cli.parse_flags(args())
//   let host = cli.flag_or(flags, "host", "127.0.0.1")

pub fun parse_flags(argv: [string]) -> map[string, string] {
    let out: map[string, string] = {}
    var i = 0
    let n = len(argv)
    while i < n {
        let tok = argv[i]
        if starts_with(tok, "--") {
            let body = substr(tok, 2, len(tok) - 2)
            let parts = split(body, "=") or []
            if len(parts) >= 2 {
                let k = parts[0]
                let v = substr(body, len(k) + 1, len(body) - len(k) - 1)
                out[k] = v
            } else {
                if i + 1 < n && !starts_with(argv[i + 1], "--") {
                    out[body] = argv[i + 1]
                    i = i + 1
                } else {
                    out[body] = "true"
                }
            }
        }
        i = i + 1
    }
    return out
}

pub fun has_flag(argv: [string], name: string) -> bool {
    let target = "--" + name
    let eq_prefix = target + "="
    for tok in argv {
        if tok == target || starts_with(tok, eq_prefix) {
            return true
        }
    }
    return false
}

pub fun flag_or(flags: map[string, string], name: string, fallback: string) -> string {
    return flags[name] or fallback
}

pub fun positional_args(argv: [string]) -> [string] {
    let out: [string] = []
    var i = 0
    let n = len(argv)
    while i < n {
        let tok = argv[i]
        if starts_with(tok, "--") {
            if !contains(tok, "=") && i + 1 < n && !starts_with(argv[i + 1], "--") {
                i = i + 1
            }
        } else {
            push(out, tok)
        }
        i = i + 1
    }
    return out
}
