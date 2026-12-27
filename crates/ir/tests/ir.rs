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
