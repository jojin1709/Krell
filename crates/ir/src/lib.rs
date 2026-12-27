//! Kestrel IR.

pub enum Instr {
    PushInt(i64),
    PushFloat(f64),
    PushBool(bool),
    PushStr(usize),
    BinOp(BinOp),
    Concat,
    Neg,
    Not,
    Call { func: String, nargs: usize },
    Jump(usize),
    JumpIfFalse(usize),
    SetVar(usize),
    GetVar(usize),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BinOp {
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
}

pub fn lower(_program: &parser::Program) -> Result<Vec<Instr>, String> {
    Err("IR lowering not implemented yet".to_string())
}
