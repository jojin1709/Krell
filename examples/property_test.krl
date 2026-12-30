fun main() -> ! {
    prop_seed(42)
    let n = prop_int(-20, 20)
    let f = prop_float(0.0, 1.0)
    let b = prop_bool()
    let s = prop_string(12)
    let xs = prop_int_array(6, -10, 10)
    let ok = prop_check_int("add_zero_identity", 100, -1000, 1000, fun(x: int) -> bool {
        return x + 0 == x
    })
    if !ok {
        fail "property failed"
    }
    say(f"n={n} f={f} b={b} slen={len(s)} xlen={len(xs)}")
}
