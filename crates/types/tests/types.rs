use lexer::lex;
use parser::parse;
use types::check;

fn check_src(src: &str) -> Result<(), types::Diagnostic> {
    let tokens = lex(src).expect("lex");
    let program = parse(&tokens).expect("parse");
    check(&program)
}

#[test]
fn hello_typechecks() {
    let src = r#"
fun add(a: int, b: int) -> int {
    return a + b
}

fun main() {
    let name = "Jojin"
    var total = add(2, 3)
    say("Hello, " + name)
    say(total)
}
"#;
    assert!(check_src(src).is_ok());
}

#[test]
fn bad_assignment_to_immutable() {
    let src = "fun main() { let x = 1 x = 2 }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("immutable"));
    assert_eq!(err.line, 1);
    assert!(err.col > 1);
}

#[test]
fn bad_type_mismatch() {
    let src = "fun main() { let x = 1 + \"hi\" }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("operator '+'"));
    assert_eq!(err.line, 1);
    assert!(err.col > 1);
}

#[test]
fn bad_unknown_variable() {
    let src = "fun main() { say(x) }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("unknown variable"));
    assert_eq!(err.line, 1);
}

#[test]
fn bad_if_condition_not_bool() {
    let src = "fun main() { if (1) { say(1) } }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("bool"));
}

#[test]
fn bad_call_arity() {
    let src = "fun add(a: int, b: int) -> int { return a + b } fun main() { say(add(1)) }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("expects 2"));
}

#[test]
fn while_and_comparison() {
    let src = "fun main() { var i = 0 while (i < 3) { i = i + 1 } say(i) }";
    assert!(check_src(src).is_ok());
}

#[test]
fn return_type_mismatch_reports_span() {
    let src = "fun f() -> int { return \"nope\" } fun main() { }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("return type mismatch"));
    assert_eq!(err.line, 1);
    assert!(err.col > 1);
}

#[test]
fn unknown_function_reports_span() {
    let src = "fun main() { nope(1) }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("unknown function 'nope'"));
    assert_eq!(err.line, 1);
    assert!(err.col > 10);
}

#[test]
fn rejects_assign_to_undeclared() {
    let src = "fun main() { y = 5 }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("unknown variable"));
}

#[test]
fn rejects_binding_void() {
    let src = "fun main() { let x = say(\"hi\") }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("void"));
}

#[test]
fn rejects_duplicate_variable_same_scope() {
    let src = "fun main() { let x = 1 let x = 2 }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("already declared"));
}

#[test]
fn accepts_valid_control_flow() {
    let src = r#"
fun main() {
    var i = 0
    while (i < 3) {
        i = i + 1
    }
    if (i == 3) { say(i) } else { say(0) }
    let f = 1.5 + 2.5
    let b = 1 < 2
}
"#;
    assert!(check_src(src).is_ok());
}

#[test]
fn rejects_missing_main() {
    let src = "fun f() -> int { return 1 }";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("main"));
}

#[test]
fn rejects_use_outside_block() {
    let src = r#"
fun main() {
    if (true) {
        let x = 1
        say(x)
    }
    say(x)
}
"#;
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("unknown variable 'x'"));
    assert_eq!(err.line, 7);
}

#[test]
fn m2_structs_arrays_len_push_for_in_and_let_contents_mutable() {
    let src = r#"
struct Point {
    x: int,
    y: int,
}

struct Node {
    val: int,
    children: [Node],
}

fun bump(p: Point, xs: [int]) {
    p.x = p.x + 1
    xs[0] = 99
    push(xs, 42)
}

fun main() {
    let p = Point { y: 2, x: 1 }
    p.x = 10
    let xs = [1, 2, 3]
    xs[1] = 20
    push(xs, 4)
    let n = len(xs)
    say(n)
    say(p)
    say(xs)

    let empty: [int] = []
    push(empty, 7)

    let root = Node { val: 1, children: [] }
    push(root.children, Node { val: 2, children: [] })

    bump(p, xs)

    for v in xs {
        say(v)
    }
}
"#;
    assert!(
        check_src(src).is_ok(),
        "unexpected error: {:?}",
        check_src(src)
    );
}

#[test]
fn m2_empty_array_without_type_is_error() {
    let src = "fun main() {\n    let xs = []\n}";
    let err = check_src(src).unwrap_err();
    assert!(err.message.contains("empty array"));
    assert_eq!(err.line, 2);
    assert!(err.help.contains("[int]"));
}

#[test]
fn m2_array_element_mismatch_and_push_mismatch() {
    let err1 = check_src("fun main() { let xs = [1, \"two\"] }").unwrap_err();
    assert!(err1.message.contains("array element has type string"));
    assert_eq!(err1.line, 1);

    let err2 = check_src("fun main() { let xs = [1] push(xs, \"hi\") }").unwrap_err();
    assert!(err2.message.contains("cannot push string"));
    assert_eq!(err2.line, 1);
}

#[test]
fn m2_len_and_index_errors() {
    let err1 = check_src("fun main() { let n = len(5) }").unwrap_err();
    assert!(err1.message.contains("'len' expects an array"));
    let err2 = check_src("fun main() { let xs = [1] say(xs[\"a\"]) }").unwrap_err();
    assert!(err2.message.contains("array index must be an int"));
    let err3 = check_src("fun main() { let x = 5 say(x[0]) }").unwrap_err();
    assert!(err3.message.contains("non-array"));
}

#[test]
fn m2_struct_field_errors_and_cycles() {
    let err_missing =
        check_src("struct P { x: int, y: int }\nfun main() { let p = P { x: 1 } }").unwrap_err();
    assert!(err_missing.message.contains("missing field"));
    assert!(err_missing.message.contains('y'));
    assert_eq!(err_missing.line, 2);

    let err_unknown =
        check_src("struct P { x: int }\nfun main() { let p = P { x: 1, z: 2 } }").unwrap_err();
    assert!(err_unknown.message.contains("no field 'z'"));
    assert_eq!(err_unknown.line, 2);

    let err_dup =
        check_src("struct P { x: int }\nfun main() { let p = P { x: 1, x: 2 } }").unwrap_err();
    assert!(err_dup.message.contains("duplicate field 'x'"));
    assert_eq!(err_dup.line, 2);

    let err_self = check_src("struct A {\n    next: A,\n}\nfun main() {}").unwrap_err();
    assert!(err_self.message.contains("directly contain itself"));
    assert_eq!(err_self.line, 2);

    let err_mutual = check_src("struct A { b: B }\nstruct B { a: A }\nfun main() {}").unwrap_err();
    assert!(err_mutual.message.contains("directly contain itself"));
}

#[test]
fn m2_for_in_scoping_and_immutable_loop_var() {
    let err_non_arr = check_src("fun main() { for x in 5 { say(x) } }").unwrap_err();
    assert!(err_non_arr.message.contains("expects an array"));

    let err_outside =
        check_src("fun main() {\n    for x in [1, 2] {\n        say(x)\n    }\n    say(x)\n}")
            .unwrap_err();
    assert!(err_outside.message.contains("unknown variable 'x'"));
    assert_eq!(err_outside.line, 5);

    let err_reassign = check_src("fun main() { for x in [1] { x = 2 } }").unwrap_err();
    assert!(err_reassign.message.contains("immutable"));
}

#[test]
fn m2_let_blocks_name_reassign_only() {
    let err = check_src("fun main() {\n    let xs = [1, 2]\n    xs = [3, 4]\n}").unwrap_err();
    assert!(err.message.contains("immutable"));
    assert_eq!(err.line, 3);
    assert!(err.help.contains("var"));
}

#[test]
fn review_rejects_float_remainder() {
    let err = check_src("fun main() {\n    let x = 5.5 % 2.0\n}").unwrap_err();
    assert!(err.message.contains("'%'"), "got: {}", err.message);
    assert_eq!(err.line, 2);
}

#[test]
fn review_rejects_duplicate_function_names() {
    let src = "fun f() -> int { return 1 }\nfun f() -> int { return 2 }\nfun main() {}";
    let err = check_src(src).unwrap_err();
    assert!(
        err.message.contains("already defined"),
        "got: {}",
        err.message
    );
    assert_eq!(err.line, 2);
}

#[test]
fn review_rejects_duplicate_parameter_names() {
    let src = "fun f(x: int, x: int) -> int { return x }\nfun main() {}";
    let err = check_src(src).unwrap_err();
    assert!(
        err.message.contains("duplicate parameter") || err.message.contains("already declared"),
        "got: {}",
        err.message
    );
    assert_eq!(err.line, 1);
}

#[test]
fn review_rejects_missing_return_paths() {
    let err1 = check_src("fun f() -> int {\n    let x = 1\n}\nfun main() {}").unwrap_err();
    assert!(err1.message.contains("return"), "got: {}", err1.message);

    let err2 = check_src("fun f(a: bool) -> int {\n    if (a) { return 1 }\n}\nfun main() {}")
        .unwrap_err();
    assert!(err2.message.contains("return"), "got: {}", err2.message);

    // Valid: both if and else return.
    assert!(check_src(
        "fun f(a: bool) -> int {\n    if (a) { return 1 } else { return 2 }\n}\nfun main() {}"
    )
    .is_ok());
}

#[test]
fn task4_break_continue_rules_and_else_if() {
    let err_b = check_src("fun main() {\n    break\n}").unwrap_err();
    assert!(err_b.message.contains("break"), "got: {}", err_b.message);
    assert_eq!(err_b.line, 2);

    let err_c = check_src("fun main() {\n    continue\n}").unwrap_err();
    assert!(err_c.message.contains("continue"), "got: {}", err_c.message);
    assert_eq!(err_c.line, 2);

    let err_ei = check_src("fun main() {\n    if (false) { } else if (123) { }\n}").unwrap_err();
    assert!(err_ei.message.contains("bool"), "got: {}", err_ei.message);
    assert_eq!(err_ei.line, 2);

    assert!(check_src(
        r#"
fun main() {
    var i = 0
    while (i < 5) {
        if (i == 1) {
            i = i + 1
            continue
        } else if (i == 3) {
            break
        }
        i = i + 1
    }
    for x in [1, 2, 3] {
        if (x == 2) { continue }
        if (x == 3) { break }
    }
}
"#
    )
    .is_ok());
}

#[test]
fn m3_error_handling_rules() {
    // Valid: fail/try/or/catch and main -> !
    assert!(check_src(
        r#"
fun divide(a: int, b: int) -> int ! {
    if (b == 0) { fail "div zero" }
    return a / b
}
fun ratio(a: int, b: int) -> int ! {
    let q = try divide(a, b)
    return q * 2
}
fun check_ok(ok: bool) -> ! {
    if (!ok) { fail "bad" }
}
fun main() -> ! {
    let x = divide(10, 2) or 0
    let y = divide(10, 0) catch err {
        say(err)
        return
    }
    try check_ok(true)
    say(x + y)
}
"#
    )
    .is_ok());

    // Ignoring a fallible result is a compile error
    let e_ign = check_src("fun f() -> int ! { return 1 }\nfun main() {\n    f()\n}").unwrap_err();
    assert!(
        e_ign.message.contains("unhandled"),
        "got: {}",
        e_ign.message
    );

    let e_void_ign = check_src("fun f() -> ! { }\nfun main() {\n    f()\n}").unwrap_err();
    assert!(
        e_void_ign.message.contains("unhandled"),
        "got: {}",
        e_void_ign.message
    );

    // Using T ! directly in say() or binding without handling
    let e_say =
        check_src("fun f() -> int ! { return 1 }\nfun main() {\n    say(f())\n}").unwrap_err();
    assert!(
        e_say.message.contains("unhandled"),
        "got: {}",
        e_say.message
    );

    let e_bind =
        check_src("fun f() -> int ! { return 1 }\nfun main() {\n    let x = f()\n}").unwrap_err();
    assert!(
        e_bind.message.contains("unhandled"),
        "got: {}",
        e_bind.message
    );

    // fail / try outside fallible function
    let e_fail = check_src("fun main() {\n    fail \"nope\"\n}").unwrap_err();
    assert!(e_fail.message.contains("fail"), "got: {}", e_fail.message);

    let e_try = check_src("fun f() -> int ! { return 1 }\nfun main() {\n    let x = try f()\n}")
        .unwrap_err();
    assert!(e_try.message.contains("try"), "got: {}", e_try.message);

    // Non-string fail
    let e_fstr = check_src("fun main() -> ! {\n    fail 123\n}").unwrap_err();
    assert!(e_fstr.message.contains("string"), "got: {}", e_fstr.message);

    // Mismatched `or` fallback
    let e_or =
        check_src("fun f() -> int ! { return 1 }\nfun main() {\n    let x = f() or \"no\"\n}")
            .unwrap_err();
    assert!(e_or.message.contains("fallback"), "got: {}", e_or.message);

    // `catch` block that falls through
    let e_catch = check_src(
        "fun f() -> int ! { return 1 }\nfun main() {\n    let x = f() catch err { say(err) }\n}",
    )
    .unwrap_err();
    assert!(
        e_catch.message.contains("must exit"),
        "got: {}",
        e_catch.message
    );
}

#[test]
fn m3_map_type_rules() {
    assert!(check_src(
        r#"
fun lookup(m: map[string, int], k: string) -> int ! {
    return try m[k]
}
fun main() {
    let m = { "a": 1, "b": 2 }
    m["c"] = 3
    let empty: map[int, string] = {}
    empty[1] = "one"
    let x = m["a"] or 0
    let y = lookup(m, "missing") catch err {
        say(err)
        return
    }
    say(x + y)
    say(len(m))
    say(has(m, "a"))
    say(remove(m, "b"))
    say(keys(m))
    for k in m {
        say(k)
    }
}
"#
    )
    .is_ok());

    let e_flt = check_src("fun main() { let m: map[float, int] = {} }").unwrap_err();
    assert!(e_flt.message.contains("map key"), "got: {}", e_flt.message);

    let e_arr = check_src("fun main() { let m: map[[int], int] = {} }").unwrap_err();
    assert!(e_arr.message.contains("map key"), "got: {}", e_arr.message);

    let e_empty = check_src("fun main() {\n    let m = {}\n}").unwrap_err();
    assert!(
        e_empty.message.contains("empty map"),
        "got: {}",
        e_empty.message
    );

    let e_get = check_src("fun main() { let m = { \"a\": 1 } say(m[\"a\"]) }").unwrap_err();
    assert!(
        e_get.message.contains("unhandled"),
        "got: {}",
        e_get.message
    );
}

#[test]
fn exhaustive_match_satisfies_return_check() {
    assert!(check_src(
        r#"
enum Light {
    Red
    Yellow
    Green
}
fun action(l: Light) -> string {
    match l {
        Light.Red => return "stop"
        Light.Yellow => return "slow"
        Light.Green => return "go"
    }
}
fun label(b: bool) -> string {
    match b {
        true => return "yes"
        false => return "no"
    }
}
fun main() {
    say(action(Light.Red))
    say(label(true))
}
"#
    )
    .is_ok());

    let err = check_src(
        r#"
enum Light {
    Red
    Yellow
    Green
}
fun bad(l: Light) -> string {
    match l {
        Light.Red => return "stop"
        Light.Yellow => {
            say("wait")
        }
        Light.Green => return "go"
    }
}
fun main() {
    say(bad(Light.Red))
}
"#,
    )
    .unwrap_err();
    assert!(
        err.message.contains("must return a value"),
        "got: {}",
        err.message
    );
}

#[test]
fn derive_json_validates_fields_and_nested_structs() {
    let ok = check_src(
        r#"
@derive(json)
struct Inner { n: int }
@derive(json)
struct Outer { name: string, inner: Inner }
fun main() -> ! {
    let o = Outer { name: "ok", inner: Inner { n: 1 } }
    let j = try o.to_json()
    let _b = try Outer_from_json(j)
}
"#,
    );
    assert!(ok.is_ok(), "unexpected err: {:?}", ok.err());

    let bad_arr =
        check_src("@derive(json)\nstruct Bad { xs: [int] }\nfun main() {}\n").unwrap_err();
    assert!(
        bad_arr.message.contains("cannot derive json"),
        "got: {}",
        bad_arr.message
    );

    let bad_nested =
        check_src("struct Raw { x: int }\n@derive(json)\nstruct Wrap { r: Raw }\nfun main() {}\n")
            .unwrap_err();
    assert!(
        bad_nested.message.contains("does not have '@derive(json)'"),
        "got: {}",
        bad_nested.message
    );
}

#[test]
fn extern_c_validates_c_abi_primitives() {
    let ok = r#"
extern "C" fun strlen(s: string) -> int
extern "C" fun llabs(x: int) -> int
extern "C" fun fabs(x: float) -> float
fun main() {
    let n = strlen("hello")
    let a = llabs(-42)
    let f = fabs(-3.5)
    say(f"{n}:{a}:{f}")
}
"#;
    assert!(check_src(ok).is_ok());

    let bad_param = "struct P { x: int }\nextern \"C\" fun foo(p: P) -> int\nfun main() {}\n";
    let err = check_src(bad_param).unwrap_err();
    assert!(
        err.message.contains("unsupported C ABI parameter type"),
        "got: {}",
        err.message
    );

    let bad_ret = "extern \"C\" fun bar() -> [int]\nfun main() {}\n";
    let err2 = check_src(bad_ret).unwrap_err();
    assert!(
        err2.message.contains("unsupported C ABI return type"),
        "got: {}",
        err2.message
    );

    let ok_ptr = r#"
extern "C" fun box_new(v: int) -> ptr
extern "C" fun box_get(p: ptr) -> int
extern "C" fun box_free(p: ptr)
fun main() {
    let h = box_new(42)
    let v = box_get(h)
    box_free(h)
    say(v)
}
"#;
    assert!(check_src(ok_ptr).is_ok());

    let bad_ptr_math = r#"
extern "C" fun box_new(v: int) -> ptr
fun main() {
    let h = box_new(1)
    let x = h + 1
    say(x)
}
"#;
    assert!(check_src(bad_ptr_math).is_err());
}

#[test]
fn generic_functions_infer_check_and_reject_mismatches() {
    let ok = r#"
fun id[T](x: T) -> T { return x }
fun wrap[T](x: T) -> T { return id(x) }
fun first[A, B](a: A, b: B) -> A { return a }
fun guard[T](x: T, ok: bool) -> T ! {
    if !ok { fail "bad" }
    return x
}
fun main() -> ! {
    let a = id(42)
    let b = wrap("hello")
    let c = first(3.5, true)
    let d = try guard(a, true)
    say(f"{a}:{b}:{c}:{d}")
}
"#;
    assert!(check_src(ok).is_ok());

    let conflict =
        "fun same[T](a: T, b: T) -> T { return a }\nfun main() { let _x = same(1, \"hi\") }\n";
    let err = check_src(conflict).unwrap_err();
    assert!(
        err.message.contains("conflicting types"),
        "got: {}",
        err.message
    );

    let bad_body =
        "fun add_self[T](x: T) -> T { return x + x }\nfun main() { let _x = add_self(true) }\n";
    assert!(check_src(bad_body).is_err());

    let bad_arity = "fun id[T](x: T) -> T { return x }\nfun main() { let _x = id(1, 2) }\n";
    assert!(check_src(bad_arity)
        .unwrap_err()
        .message
        .contains("expects 1"));
}

#[test]
fn rejects_extern_c_inside_restricted_functions_direct_helper_lambda_and_scope() {
    // 1. Direct extern "C" inside @allow(net: false)
    let direct_allow = r#"
extern "C" fun llabs(x: int) -> int
@allow(net: false)
fun main() {
    say(llabs(-5))
}
"#;
    let err = check_src(direct_allow).expect_err("direct extern inside @allow must fail");
    assert!(err.message.contains("extern"), "got: {}", err.message);

    // 2. Direct extern "C" inside @limit(steps: 100)
    let direct_limit = r#"
extern "C" fun llabs(x: int) -> int
@limit(steps: 100)
fun main() {
    say(llabs(-5))
}
"#;
    let err = check_src(direct_limit).expect_err("direct extern inside @limit must fail");
    assert!(err.message.contains("extern"), "got: {}", err.message);

    // 3. Indirect extern "C" through a helper function
    let via_helper = r#"
extern "C" fun llabs(x: int) -> int
fun wrap(v: int) -> int {
    return llabs(v)
}
@allow(fs.read: false)
fun main() {
    say(wrap(-5))
}
"#;
    let err = check_src(via_helper).expect_err("extern via helper inside @allow must fail");
    assert!(err.message.contains("extern"), "got: {}", err.message);

    // 4. Indirect extern "C" inside an inline lambda passed to scope()
    let via_scope_lambda = r#"
extern "C" fun llabs(x: int) -> int
@limit(memory: 1MB)
fun main() {
    scope(fun() {
        let _x = llabs(-9)
    })
}
"#;
    let err =
        check_src(via_scope_lambda).expect_err("extern inside scope lambda under @limit must fail");
    assert!(err.message.contains("extern"), "got: {}", err.message);

    // 5. Indirect extern "C" through race()
    let via_race = r#"
extern "C" fun llabs(x: int) -> int
fun a() {
    let _x = llabs(-1)
}
fun b() {
    let _y = 1
}
@allow(net: false)
fun main() {
    let _w = race(a, b)
}
"#;
    let err = check_src(via_race).expect_err("extern via race under @allow must fail");
    assert!(err.message.contains("extern"), "got: {}", err.message);

    // 6. Unrestricted caller calling extern "C" must still succeed.
    let unrestricted = r#"
extern "C" fun llabs(x: int) -> int
fun main() {
    say(llabs(-5))
}
"#;
    assert!(check_src(unrestricted).is_ok());
}

#[test]
fn generic_structs_and_enums_monomorphize_and_check_arity() {
    let ok = r#"
struct Box[T] { value: T }
struct Pair[A, B] { first: A, second: B }
enum Option[T] { Some, None }
enum Result[T, E] { Ok, Err }

fun unbox_int(b: Box[int]) -> int {
    return b.value
}

fun main() {
    let bi: Box[int] = Box[int] { value: 42 }
    let bs: Box[string] = Box[string] { value: "hi" }
    let p: Pair[int, string] = Pair[int, string] { first: unbox_int(bi), second: bs.value }
    let opt: Option[string] = Option[string].Some
    let res: Result[int, string] = Result[int, string].Ok
    match opt {
        Option[string].Some => say(p.second)
        Option[string].None => say("none")
    }
    match res {
        Result[int, string].Ok => say(p.first)
        Result[int, string].Err => say("err")
    }
}
"#;
    assert!(check_src(ok).is_ok(), "err: {:?}", check_src(ok));

    let bad_arity = r#"
struct Box[T] { value: T }
fun main() {
    let _b: Box[int, string] = Box[int, string] { value: 1 }
}
"#;
    let err = check_src(bad_arity).unwrap_err();
    assert!(
        err.message.contains("expects 1 type argument"),
        "got: {}",
        err.message
    );
}

#[test]
fn generic_enum_payloads_check_types_bindings_and_errors() {
    let ok = r#"
struct Box[T] { value: T }
enum Option[T] { Some(T), None }
enum Result[T, E] { Ok(T), Err(E) }

fun main() {
    let oi: Option[int] = Option[int].Some(42)
    let on: Option[int] = Option[int].None
    let os: Option[string] = Option[string].Some("hi")
    let ro: Result[int, string] = Result[int, string].Ok(7)
    let re: Result[int, string] = Result[int, string].Err("oops")
    let nb: Option[Box[int]] = Option[Box[int]].Some(Box[int] { value: 9 })

    match oi {
        Option[int].Some(v) => say(v + 1)
        Option[int].None => say(0)
    }
    match on {
        Option[int].Some(v) => say(v)
        Option[int].None => say("none")
    }
    match os {
        Option[string].Some(s) => say(s)
        Option[string].None => say("empty")
    }
    match ro {
        Result[int, string].Ok(n) => say(n)
        Result[int, string].Err(e) => say(e)
    }
    match re {
        Result[int, string].Ok(n) => say(n)
        Result[int, string].Err(e) => say(e)
    }
    match nb {
        Option[Box[int]].Some(b) => say(b.value)
        Option[Box[int]].None => say(0)
    }
}
"#;
    assert!(check_src(ok).is_ok(), "err: {:?}", check_src(ok));

    // Wrong payload type
    let bad_payload = r#"
enum Option[T] { Some(T), None }
fun main() { let _x: Option[int] = Option[int].Some("wrong") }
"#;
    assert!(check_src(bad_payload)
        .unwrap_err()
        .message
        .contains("expects payload int"));

    // Payload variant missing argument
    let missing_arg = r#"
enum Option[T] { Some(T), None }
fun main() { let _x: Option[int] = Option[int].Some }
"#;
    assert!(check_src(missing_arg)
        .unwrap_err()
        .message
        .contains("requires a payload argument"));

    // Unit variant called with argument
    let unit_arg = r#"
enum Option[T] { Some(T), None }
fun main() { let _x: Option[int] = Option[int].None(1) }
"#;
    assert!(check_src(unit_arg)
        .unwrap_err()
        .message
        .contains("does not take any arguments"));

    // Binding on unit variant
    let bad_bind = r#"
enum Option[T] { Some(T), None }
fun main() {
    let x: Option[int] = Option[int].None
    match x {
        Option[int].Some(v) => say(v)
        Option[int].None(bad) => say(bad)
    }
}
"#;
    assert!(check_src(bad_bind)
        .unwrap_err()
        .message
        .contains("has no payload to bind"));
}
