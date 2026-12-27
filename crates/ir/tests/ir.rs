use ir::{lower, Instr};
use lexer::lex;
use parser::parse;

fn lower_src(src: &str) -> ir::Program {
    let tokens = lex(src).expect("lex");
    let ast = parse(&tokens).expect("parse");
    lower(&ast).expect("lower")
}

#[test]
fn lowers_hello_example() {
    let p = lower_src(
        "fun add(a: int, b: int) -> int {\n    return a + b\n}\n\nfun main() {\n    let name = \"Jojin\"\n    var total = add(2, 3)\n    say(\"Hello, \" + name)\n    say(total)\n}\n",
    );
    assert_eq!(p.functions.len(), 2);
    assert_eq!(p.functions[0].name, "add");
    assert_eq!(p.functions[1].name, "main");
    // string table should contain "Jojin" and "Hello, " and maybe folded? "Hello, " + name is not foldable because name is not known-as-literal at concat point? actually name was set from literal "Jojin" so it IS known.
    // So "Hello, " + name should fold to "Hello, Jojin".
    assert!(p.string_table.iter().any(|s| s == "Jojin"));
}

#[test]
fn lowers_if_and_while() {
    let p = lower_src(
        "fun main() { var i = 0 while (i < 3) { i = i + 1 } if (i == 3) { say(i) } else { say(0) } }",
    );
    let main = p.functions.iter().find(|f| f.name == "main").unwrap();
    assert!(main
        .instrs
        .iter()
        .any(|i| matches!(i, Instr::JumpIfFalse(_))));
    assert!(main.instrs.iter().any(|i| matches!(i, Instr::Jump(_))));
}

#[test]
fn concat_folded_when_both_known() {
    let p = lower_src("fun main() { let a = \"Hello, \" let b = \"Jojin\" say(a + b) }");
    // should have folded to "Hello, Jojin"
    assert!(p.string_table.iter().any(|s| s == "Hello, Jojin"));
    let main = p.functions.iter().find(|f| f.name == "main").unwrap();
    // no Concat instruction needed
    assert!(!main.instrs.iter().any(|i| matches!(i, Instr::Concat)));
}

#[test]
fn m2_lowers_structs_field_read_write_and_source_lines() {
    let src = r#"struct Point {
    x: int,
    y: int,
}

fun main() {
    let p = Point { y: 2, x: 1 }
    p.x = 10
    say(p.x)
}
"#;
    let tokens = lexer::lex(src).expect("lex");
    let ast = parser::parse(&tokens).expect("parse");
    let p = ir::lower_with_file(&ast, "point.ks").expect("lower");
    assert_eq!(p.source_file, "point.ks");
    assert_eq!(p.structs.len(), 1);
    assert_eq!(p.structs[0].name, "Point");
    assert_eq!(p.structs[0].field_names, vec!["x", "y"]);

    let main = p.functions.iter().find(|f| f.name == "main").unwrap();
    assert_eq!(main.instrs.len(), main.lines.len());
    // Field initializers are reordered to declaration order: x=1, then y=2.
    let pos_new = main
        .instrs
        .iter()
        .position(|i| {
            matches!(
                i,
                Instr::NewStruct {
                    struct_id: 0,
                    nfields: 2
                }
            )
        })
        .expect("NewStruct");
    assert_eq!(main.instrs[pos_new - 2], Instr::PushInt(1));
    assert_eq!(main.instrs[pos_new - 1], Instr::PushInt(2));
    assert_eq!(main.lines[pos_new], 7);

    assert!(main.instrs.iter().any(|i| matches!(
        i,
        Instr::SetField {
            offset: 0,
            is_heap: false
        }
    )));
    assert!(main.instrs.iter().any(|i| matches!(
        i,
        Instr::GetField {
            offset: 0,
            kind: ir::ValKind::Int
        }
    )));
    assert!(main
        .instrs
        .iter()
        .any(|i| matches!(i, Instr::ReleaseVar(_))));
}

#[test]
fn m2_lowers_arrays_len_push_and_for_in_snapshot() {
    let src = r#"fun main() {
    let xs = [1, 2, 3]
    let empty: [string] = []
    xs[0] = len(xs)
    push(xs, 4)
    for v in xs {
        say(v)
    }
}
"#;
    let p = lower_src(src);
    let main = p.functions.iter().find(|f| f.name == "main").unwrap();
    assert_eq!(main.instrs.len(), main.lines.len());
    assert!(main.instrs.iter().any(|i| matches!(
        i,
        Instr::NewArray {
            len: 3,
            elem_kind: ir::ValKind::Int
        }
    )));
    assert!(main.instrs.iter().any(|i| matches!(
        i,
        Instr::NewArray {
            len: 0,
            elem_kind: ir::ValKind::Heap
        }
    )));
    assert!(main.instrs.iter().any(|i| matches!(
        i,
        Instr::SetIndex {
            elem_is_heap: false
        }
    )));
    assert!(main.instrs.iter().any(|i| matches!(i, Instr::ArrayPush)));
    // len(xs) + 1 snapshot inside for-in
    let len_count = main
        .instrs
        .iter()
        .filter(|i| matches!(i, Instr::ArrayLen))
        .count();
    assert_eq!(len_count, 2);
}

#[test]
fn m2_releases_heap_vars_on_block_exit() {
    let src = r#"fun main() {
    if (true) {
        let a = [1, 2]
        say(len(a))
    }
    let b = "hi"
    say(b)
}
"#;
    let p = lower_src(src);
    let main = p.functions.iter().find(|f| f.name == "main").unwrap();
    // Inside if-block, `a` is released before leaving the block.
    let release_count = main
        .instrs
        .iter()
        .filter(|i| matches!(i, Instr::ReleaseVar(_)))
        .count();
    assert!(
        release_count >= 2,
        "expected at least 2 ReleaseVar, got {}",
        release_count
    );
}

#[test]
fn review_return_empty_array_preserves_elem_kind() {
    let src = r#"
fun empty_strs() -> [string] {
    return []
}
fun main() {
    let xs = empty_strs()
    say(len(xs))
}
"#;
    let p = lower_src(src);
    let f = p.functions.iter().find(|f| f.name == "empty_strs").unwrap();
    assert!(
        f.instrs.iter().any(|i| matches!(
            i,
            Instr::NewArray {
                len: 0,
                elem_kind: ir::ValKind::Heap
            }
        )),
        "expected NewArray with ValKind::Heap, got: {:?}",
        f.instrs
    );
}
