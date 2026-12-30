//! Minimal true `wasm32` WebAssembly binary emitter for pure/compute Krell modules.
//!
//! Targets WebAssembly 1.0 MVP (`\0asm\x01\x00\x00\x00`) with zero external dependencies.
//! Supports `int` (`i64`), `float` (`f64`), `bool` (`i64` 0/1), `void`, local variables,
//! arithmetic/comparisons, function calls, and structured control flow (`if`/`else`/`while`).
//!
//! Host-bound capabilities (`fs`, `net`, threads, OS env/time, `extern "C"`, test mocks)
//! and heap-allocated types are rejected at compile time with explicit diagnostics.

use std::collections::{BTreeSet, HashMap};

use ir::{FunctionInstr, Instr, Program, ValType};
use parser::BinOp;

const WASM_MAGIC: [u8; 8] = [0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
const VAL_I32: u8 = 0x7F;
const VAL_I64: u8 = 0x7E;
const VAL_F64: u8 = 0x7C;
const BLOCK_EMPTY: u8 = 0x40;

fn host_builtin_name(instr: &Instr) -> Option<&'static str> {
    match instr {
        Instr::ReadFile { .. } => Some("read_file"),
        Instr::WriteFile { .. } => Some("write_file"),
        Instr::AppendFile { .. } => Some("append_file"),
        Instr::FileExists => Some("file_exists"),
        Instr::ListDir { .. } => Some("list_dir"),
        Instr::MakeDir { .. } => Some("make_dir"),
        Instr::DeleteFile { .. } => Some("delete_file"),
        Instr::InputLine { .. } => Some("input"),
        Instr::HttpGet { .. } => Some("http_get"),
        Instr::HttpPost { .. } => Some("http_post"),
        Instr::HttpStreamOpen { .. } => Some("http_stream_open"),
        Instr::HttpStreamNext { .. } => Some("http_stream_next"),
        Instr::HttpStreamClose => Some("http_stream_close"),
        Instr::HttpServe { .. } => Some("http_serve"),
        Instr::TcpListen { .. } => Some("tcp_listen"),
        Instr::TcpAccept { .. } => Some("tcp_accept"),
        Instr::TcpRead { .. } => Some("tcp_read"),
        Instr::TcpWrite { .. } => Some("tcp_write"),
        Instr::TcpClose => Some("tcp_close"),
        Instr::Spawn { .. } => Some("spawn"),
        Instr::Join => Some("join"),
        Instr::JoinTimeout { .. } => Some("join_timeout"),
        Instr::Scope { .. } => Some("scope"),
        Instr::Race { .. } => Some("race"),
        Instr::Env { .. } => Some("env"),
        Instr::Args => Some("args"),
        Instr::TimeMs => Some("time_ms"),
        Instr::Sleep => Some("sleep"),
        Instr::MockFs => Some("mock_fs"),
        Instr::MockHttp => Some("mock_http"),
        Instr::MockReset => Some("mock_reset"),
        Instr::PropSeed => Some("prop_seed"),
        Instr::PropInt => Some("prop_int"),
        Instr::PropFloat => Some("prop_float"),
        Instr::PropBool => Some("prop_bool"),
        Instr::PropString => Some("prop_string"),
        Instr::PropIntArray => Some("prop_int_array"),
        Instr::PropCheckInt { .. } => Some("prop_check_int"),
        Instr::CallExtern { name, .. } => Some(if name.is_empty() {
            "extern \"C\""
        } else {
            "extern \"C\" call"
        }),
        _ => None,
    }
}

fn wasm_valtype(ty: &ValType) -> Result<Option<u8>, String> {
    match ty {
        ValType::Int | ValType::Bool => Ok(Some(VAL_I64)),
        ValType::Float => Ok(Some(VAL_F64)),
        ValType::Void => Ok(None),
        ValType::Str
        | ValType::Ptr
        | ValType::Struct(_)
        | ValType::Array(_)
        | ValType::Map(_, _)
        | ValType::Json => Err(format!(
            "target 'wasm32' prototype only supports pure compute types (int, float, bool, void); found {ty:?}. Compile natively (omit --target wasm32) for heap/FFI types."
        )),
    }
}

fn push_uleb128(out: &mut Vec<u8>, mut val: u64) {
    loop {
        let mut byte = (val & 0x7F) as u8;
        val >>= 7;
        if val != 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if val == 0 {
            break;
        }
    }
}

fn push_sleb128(out: &mut Vec<u8>, mut val: i64) {
    loop {
        let byte = (val & 0x7F) as u8;
        val >>= 7;
        let done = (val == 0 && (byte & 0x40) == 0) || (val == -1 && (byte & 0x40) != 0);
        if done {
            out.push(byte);
            break;
        }
        out.push(byte | 0x80);
    }
}

fn push_name(out: &mut Vec<u8>, s: &str) {
    push_uleb128(out, s.len() as u64);
    out.extend_from_slice(s.as_bytes());
}

fn push_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
    out.push(id);
    push_uleb128(out, payload.len() as u64);
    out.extend_from_slice(payload);
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum WTy {
    I64,
    F64,
}

fn valtype_wty(ty: &ValType) -> Result<WTy, String> {
    match ty {
        ValType::Int | ValType::Bool => Ok(WTy::I64),
        ValType::Float => Ok(WTy::F64),
        other => Err(format!(
            "target 'wasm32' prototype does not support {other:?} values; use int, float, or bool."
        )),
    }
}

fn emit_instr(
    code: &mut Vec<u8>,
    instr: &Instr,
    func: &FunctionInstr,
    func_indices: &HashMap<String, u32>,
    func_sigs: &HashMap<String, (Vec<WTy>, Option<WTy>)>,
    stack: &mut Vec<WTy>,
    line: usize,
) -> Result<(), String> {
    if let Some(name) = host_builtin_name(instr) {
        return Err(format!(
            "line {line}: target 'wasm32' does not support host builtin '{name}'. Hint: Compile natively (omit --target wasm32) or keep wasm32 modules pure compute."
        ));
    }
    match instr {
        Instr::PushInt(v) => {
            code.push(0x42); // i64.const
            push_sleb128(code, *v);
            stack.push(WTy::I64);
        }
        Instr::PushBool(b) => {
            code.push(0x42); // i64.const
            push_sleb128(code, i64::from(*b));
            stack.push(WTy::I64);
        }
        Instr::PushFloat(f) => {
            code.push(0x44); // f64.const
            code.extend_from_slice(&f.to_le_bytes());
            stack.push(WTy::F64);
        }
        Instr::GetVar(idx) => {
            code.push(0x20); // local.get
            push_uleb128(code, *idx as u64);
            let ty = func
                .local_types
                .get(*idx)
                .ok_or_else(|| format!("line {line}: invalid local slot {idx}"))?;
            stack.push(valtype_wty(ty)?);
        }
        Instr::SetVar(idx) => {
            code.push(0x21); // local.set
            push_uleb128(code, *idx as u64);
            let _ = stack.pop();
        }
        Instr::Pop => {
            code.push(0x1A); // drop
            let _ = stack.pop();
        }
        Instr::ReleaseVar(_) | Instr::StepCheck => {
            // No heap locals or host step counter in pure compute wasm32 MVP.
        }
        Instr::Neg => {
            let ty = stack.pop().unwrap_or(WTy::I64);
            match ty {
                WTy::I64 => {
                    // 0 - x using temp? Even simpler: multiply by -1!
                    code.push(0x42); // i64.const -1
                    push_sleb128(code, -1);
                    code.push(0x7E); // i64.mul
                    stack.push(WTy::I64);
                }
                WTy::F64 => {
                    code.push(0x9A); // f64.neg
                    stack.push(WTy::F64);
                }
            }
        }
        Instr::Not => {
            let _ = stack.pop();
            code.push(0x50); // i64.eqz -> i32
            code.push(0xAD); // i64.extend_i32_u -> i64
            stack.push(WTy::I64);
        }
        Instr::IntToFloat => {
            let _ = stack.pop();
            code.push(0xB9); // f64.convert_i64_s
            stack.push(WTy::F64);
        }
        Instr::MathAbsFloat => {
            let _ = stack.pop();
            code.push(0x99); // f64.abs
            stack.push(WTy::F64);
        }
        Instr::MathFloor => {
            let _ = stack.pop();
            code.push(0x9C); // f64.floor
            stack.push(WTy::F64);
        }
        Instr::MathCeil => {
            let _ = stack.pop();
            code.push(0x9B); // f64.ceil
            stack.push(WTy::F64);
        }
        Instr::MathRound => {
            let _ = stack.pop();
            code.push(0x9E); // f64.nearest
            stack.push(WTy::F64);
        }
        Instr::MathSqrt => {
            let _ = stack.pop();
            code.push(0x9F); // f64.sqrt
            stack.push(WTy::F64);
        }
        Instr::BinOp(op) => {
            let rhs = stack.pop().unwrap_or(WTy::I64);
            let lhs = stack.pop().unwrap_or(WTy::I64);
            let is_float = lhs == WTy::F64 || rhs == WTy::F64;
            match (op, is_float) {
                (BinOp::Add, false) => {
                    code.push(0x7C); // i64.add
                    stack.push(WTy::I64);
                }
                (BinOp::Sub, false) => {
                    code.push(0x7D); // i64.sub
                    stack.push(WTy::I64);
                }
                (BinOp::Mul, false) => {
                    code.push(0x7E); // i64.mul
                    stack.push(WTy::I64);
                }
                (BinOp::Div, false) => {
                    code.push(0x7F); // i64.div_s
                    stack.push(WTy::I64);
                }
                (BinOp::Rem, false) => {
                    code.push(0x81); // i64.rem_s
                    stack.push(WTy::I64);
                }
                (BinOp::Add, true) => {
                    code.push(0xA0); // f64.add
                    stack.push(WTy::F64);
                }
                (BinOp::Sub, true) => {
                    code.push(0xA1); // f64.sub
                    stack.push(WTy::F64);
                }
                (BinOp::Mul, true) => {
                    code.push(0xA2); // f64.mul
                    stack.push(WTy::F64);
                }
                (BinOp::Div, true) => {
                    code.push(0xA3); // f64.div
                    stack.push(WTy::F64);
                }
                (BinOp::Eq, false) => {
                    code.push(0x51); // i64.eq
                    code.push(0xAD); // i64.extend_i32_u
                    stack.push(WTy::I64);
                }
                (BinOp::Ne, false) => {
                    code.push(0x52); // i64.ne
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Lt, false) => {
                    code.push(0x53); // i64.lt_s
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Gt, false) => {
                    code.push(0x55); // i64.gt_s
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Le, false) => {
                    code.push(0x57); // i64.le_s
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Ge, false) => {
                    code.push(0x59); // i64.ge_s
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Eq, true) => {
                    code.push(0x61); // f64.eq
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Ne, true) => {
                    code.push(0x62); // f64.ne
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Lt, true) => {
                    code.push(0x63); // f64.lt
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Gt, true) => {
                    code.push(0x64); // f64.gt
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Le, true) => {
                    code.push(0x65); // f64.le
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Ge, true) => {
                    code.push(0x66); // f64.ge
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::And, _) => {
                    code.push(0x83); // i64.and
                    stack.push(WTy::I64);
                }
                (BinOp::Or, _) => {
                    code.push(0x84); // i64.or
                    stack.push(WTy::I64);
                }
                (BinOp::Rem, true) => {
                    return Err(format!(
                        "line {line}: float remainder is not supported on wasm32"
                    ));
                }
            }
        }
        Instr::Call {
            func: callee,
            nargs,
        } => {
            let fidx = func_indices
                .get(callee)
                .ok_or_else(|| format!("line {line}: unknown function '{callee}' on wasm32"))?;
            for _ in 0..*nargs {
                let _ = stack.pop();
            }
            code.push(0x10); // call
            push_uleb128(code, *fidx as u64);
            if let Some((_, Some(ret))) = func_sigs.get(callee) {
                stack.push(*ret);
            }
        }
        Instr::Return | Instr::ReturnVoid => {
            code.push(0x0F); // return
            stack.clear();
        }
        other => {
            return Err(format!(
                "line {line}: instruction '{other:?}' is not yet supported by the pure-compute wasm32 target. Hint: Compile natively (omit --target wasm32)."
            ));
        }
    }
    Ok(())
}

fn encode_function_body(
    func: &FunctionInstr,
    func_indices: &HashMap<String, u32>,
    func_sigs: &HashMap<String, (Vec<WTy>, Option<WTy>)>,
) -> Result<Vec<u8>, String> {
    if func.is_fallible {
        return Err(format!(
            "function '{}': target 'wasm32' prototype does not yet support fallible (`-> T !`) functions. Hint: Compile natively (omit --target wasm32).",
            func.name
        ));
    }

    // Collect basic block leaders.
    let mut has_jumps = false;
    let mut leaders: BTreeSet<usize> = BTreeSet::new();
    leaders.insert(0);
    for (i, ins) in func.instrs.iter().enumerate() {
        match ins {
            Instr::Jump(t) | Instr::JumpIfFalse(t) => {
                has_jumps = true;
                if *t < func.instrs.len() {
                    leaders.insert(*t);
                }
                if i + 1 < func.instrs.len() {
                    leaders.insert(i + 1);
                }
            }
            Instr::Return | Instr::ReturnVoid if i + 1 < func.instrs.len() => {
                leaders.insert(i + 1);
            }
            _ => {}
        }
    }

    // Declare extra locals (beyond params).
    let nparams = func.params.len();
    let mut local_decls: Vec<(u32, u8)> = Vec::new();
    for ty in func.local_types.iter().skip(nparams) {
        let w = wasm_valtype(ty)?
            .ok_or_else(|| format!("function '{}': void local not supported", func.name))?;
        local_decls.push((1, w));
    }
    let pc_local_idx = func.local_types.len() as u32;
    if has_jumps {
        local_decls.push((1, VAL_I32));
    }

    let mut body = Vec::new();
    push_uleb128(&mut body, local_decls.len() as u64);
    for (count, ty) in &local_decls {
        push_uleb128(&mut body, *count as u64);
        body.push(*ty);
    }

    if !has_jumps {
        let mut stack = Vec::new();
        for (i, ins) in func.instrs.iter().enumerate() {
            let line = func.lines.get(i).copied().unwrap_or(1);
            emit_instr(
                &mut body,
                ins,
                func,
                func_indices,
                func_sigs,
                &mut stack,
                line,
            )?;
        }
        if !matches!(func.instrs.last(), Some(Instr::Return | Instr::ReturnVoid)) {
            match wasm_valtype(&func.ret)? {
                Some(VAL_I64) => {
                    body.push(0x42);
                    push_sleb128(&mut body, 0);
                }
                Some(VAL_F64) => {
                    body.push(0x44);
                    body.extend_from_slice(&0.0f64.to_le_bytes());
                }
                _ => {}
            }
        }
        body.push(0x0B); // end
        return Ok(body);
    }

    // Multi-block structured dispatcher loop (100% valid WASM 1.0 MVP).
    let leader_list: Vec<usize> = leaders.into_iter().collect();
    let block_of: HashMap<usize, usize> = leader_list
        .iter()
        .enumerate()
        .map(|(bi, &pc)| (pc, bi))
        .collect();
    let nblocks = leader_list.len();

    // pc = 0
    body.push(0x41); // i32.const 0
    push_sleb128(&mut body, 0);
    body.push(0x21); // local.set pc
    push_uleb128(&mut body, pc_local_idx as u64);

    // (loop $dispatch
    body.push(0x03);
    body.push(BLOCK_EMPTY);
    // (block $b_exit
    body.push(0x02);
    body.push(BLOCK_EMPTY);
    // Nested blocks: innermost is $b_0, outermost is $b_{nblocks-1}.
    for _ in 0..nblocks {
        body.push(0x02);
        body.push(BLOCK_EMPTY);
    }
    // br_table $b_0 $b_1 ... $b_{n-1} $b_exit (local.get $pc)
    body.push(0x20); // local.get pc
    push_uleb128(&mut body, pc_local_idx as u64);
    body.push(0x0E); // br_table
    push_uleb128(&mut body, nblocks as u64);
    for bi in 0..nblocks {
        push_uleb128(&mut body, bi as u64);
    }
    push_uleb128(&mut body, nblocks as u64); // default -> $b_exit

    // Close each block and emit its instructions.
    // Stack depth from inside block bi:
    //   $b_exit is at depth (nblocks - 1 - bi)
    //   $dispatch loop is at depth (nblocks - bi)
    for (bi, &start) in leader_list.iter().enumerate() {
        body.push(0x0B); // end block bi
        let end = leader_list
            .get(bi + 1)
            .copied()
            .unwrap_or(func.instrs.len());
        let exit_depth = (nblocks - 1 - bi) as u64;
        let dispatch_depth = (nblocks - bi) as u64;
        let mut stack = Vec::new();
        let mut terminated = false;
        for (i, ins) in func.instrs[start..end].iter().enumerate() {
            let abs_i = start + i;
            let line = func.lines.get(abs_i).copied().unwrap_or(1);
            match ins {
                Instr::Jump(target) => {
                    if let Some(&tb) = block_of.get(target) {
                        body.push(0x41); // i32.const tb
                        push_sleb128(&mut body, tb as i64);
                        body.push(0x21); // local.set pc
                        push_uleb128(&mut body, pc_local_idx as u64);
                        body.push(0x0C); // br $dispatch
                        push_uleb128(&mut body, dispatch_depth);
                    } else {
                        body.push(0x0C); // br $b_exit
                        push_uleb128(&mut body, exit_depth);
                    }
                    terminated = true;
                }
                Instr::JumpIfFalse(target) => {
                    let _ = stack.pop();
                    // condition is i64 on stack; if == 0 jump to target else fall through to next block.
                    body.push(0x50); // i64.eqz -> i32
                    body.push(0x04); // if
                    body.push(BLOCK_EMPTY);
                    if let Some(&tb) = block_of.get(target) {
                        body.push(0x41);
                        push_sleb128(&mut body, tb as i64);
                    } else {
                        body.push(0x41);
                        push_sleb128(&mut body, nblocks as i64);
                    }
                    body.push(0x21);
                    push_uleb128(&mut body, pc_local_idx as u64);
                    body.push(0x05); // else
                    if bi + 1 < nblocks {
                        body.push(0x41);
                        push_sleb128(&mut body, (bi + 1) as i64);
                    } else {
                        body.push(0x41);
                        push_sleb128(&mut body, nblocks as i64);
                    }
                    body.push(0x21);
                    push_uleb128(&mut body, pc_local_idx as u64);
                    body.push(0x0B); // end if
                    body.push(0x0C); // br $dispatch
                    push_uleb128(&mut body, dispatch_depth);
                    terminated = true;
                }
                Instr::Return | Instr::ReturnVoid => {
                    emit_instr(
                        &mut body,
                        ins,
                        func,
                        func_indices,
                        func_sigs,
                        &mut stack,
                        line,
                    )?;
                    terminated = true;
                }
                _ => {
                    emit_instr(
                        &mut body,
                        ins,
                        func,
                        func_indices,
                        func_sigs,
                        &mut stack,
                        line,
                    )?;
                }
            }
        }
        if !terminated {
            if bi + 1 < nblocks {
                body.push(0x41);
                push_sleb128(&mut body, (bi + 1) as i64);
                body.push(0x21);
                push_uleb128(&mut body, pc_local_idx as u64);
                body.push(0x0C); // br $dispatch
                push_uleb128(&mut body, dispatch_depth);
            } else {
                body.push(0x0C); // br $b_exit
                push_uleb128(&mut body, exit_depth);
            }
        }
    }

    body.push(0x0B); // end $b_exit
    body.push(0x0B); // end $dispatch

    // Default unreachable/zero return if execution falls off the exit block.
    match wasm_valtype(&func.ret)? {
        Some(VAL_I64) => {
            body.push(0x42);
            push_sleb128(&mut body, 0);
        }
        Some(VAL_F64) => {
            body.push(0x44);
            body.extend_from_slice(&0.0f64.to_le_bytes());
        }
        _ => {}
    }
    body.push(0x0B); // end function
    Ok(body)
}

/// Emit a valid WebAssembly 1.0 MVP module (`.wasm`) for pure/compute Krell code.
pub fn generate_wasm32(program: &Program) -> Result<Vec<u8>, String> {
    if !program.extern_funs.is_empty() {
        let names: Vec<&str> = program
            .extern_funs
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        return Err(format!(
            "target 'wasm32' does not support extern \"C\" FFI declarations ({}). Hint: Compile natively (omit --target wasm32) for native C libraries.",
            names.join(", ")
        ));
    }

    let mut func_indices: HashMap<String, u32> = HashMap::new();
    let mut func_sigs: HashMap<String, (Vec<WTy>, Option<WTy>)> = HashMap::new();

    for (idx, f) in program.functions.iter().enumerate() {
        func_indices.insert(f.name.clone(), idx as u32);
        let mut params = Vec::with_capacity(f.param_types.len());
        for pt in &f.param_types {
            params.push(valtype_wty(pt)?);
        }
        let ret = match wasm_valtype(&f.ret)? {
            Some(VAL_I64) => Some(WTy::I64),
            Some(VAL_F64) => Some(WTy::F64),
            _ => None,
        };
        func_sigs.insert(f.name.clone(), (params, ret));
    }

    // Section 1: Type section.
    let mut type_sec = Vec::new();
    push_uleb128(&mut type_sec, program.functions.len() as u64);
    for f in &program.functions {
        type_sec.push(0x60); // func type
        push_uleb128(&mut type_sec, f.param_types.len() as u64);
        for pt in &f.param_types {
            type_sec.push(wasm_valtype(pt)?.unwrap_or(VAL_I64));
        }
        match wasm_valtype(&f.ret)? {
            Some(r) => {
                push_uleb128(&mut type_sec, 1);
                type_sec.push(r);
            }
            None => push_uleb128(&mut type_sec, 0),
        }
    }

    // Section 3: Function section.
    let mut func_sec = Vec::new();
    push_uleb128(&mut func_sec, program.functions.len() as u64);
    for idx in 0..program.functions.len() {
        push_uleb128(&mut func_sec, idx as u64);
    }

    // Section 7: Export section (exports every function by name).
    let mut export_sec = Vec::new();
    push_uleb128(&mut export_sec, program.functions.len() as u64);
    for (idx, f) in program.functions.iter().enumerate() {
        push_name(&mut export_sec, &f.name);
        export_sec.push(0x00); // func export
        push_uleb128(&mut export_sec, idx as u64);
    }

    // Section 10: Code section.
    let mut code_sec = Vec::new();
    push_uleb128(&mut code_sec, program.functions.len() as u64);
    for f in &program.functions {
        let body = encode_function_body(f, &func_indices, &func_sigs)?;
        push_uleb128(&mut code_sec, body.len() as u64);
        code_sec.extend_from_slice(&body);
    }

    let mut out = Vec::new();
    out.extend_from_slice(&WASM_MAGIC);
    push_section(&mut out, 1, &type_sec);
    push_section(&mut out, 3, &func_sec);
    push_section(&mut out, 7, &export_sec);
    push_section(&mut out, 10, &code_sec);
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn mk_fn(
        name: &str,
        param_types: Vec<ValType>,
        ret: ValType,
        instrs: Vec<Instr>,
    ) -> FunctionInstr {
        let n = instrs.len();
        let nlocals = param_types.len();
        FunctionInstr {
            name: name.to_string(),
            params: (0..nlocals).collect(),
            param_types: param_types.clone(),
            ret,
            is_fallible: false,
            limit: None,
            allow: None,
            instrs,
            lines: vec![1; n],
            nlocals,
            local_types: param_types,
        }
    }

    #[test]
    fn emits_valid_wasm_header_and_exports_for_pure_compute() {
        let prog = Program {
            source_file: "math.krl".to_string(),
            string_table: Vec::new(),
            structs: Vec::new(),
            has_limits: false,
            extern_funs: Vec::new(),
            functions: vec![
                mk_fn(
                    "add",
                    vec![ValType::Int, ValType::Int],
                    ValType::Int,
                    vec![
                        Instr::GetVar(0),
                        Instr::GetVar(1),
                        Instr::BinOp(BinOp::Add),
                        Instr::Return,
                    ],
                ),
                mk_fn(
                    "main",
                    vec![],
                    ValType::Int,
                    vec![
                        Instr::PushInt(20),
                        Instr::PushInt(22),
                        Instr::Call {
                            func: "add".to_string(),
                            nargs: 2,
                        },
                        Instr::Return,
                    ],
                ),
            ],
        };
        let bytes = generate_wasm32(&prog).expect("wasm32 emit");
        assert_eq!(&bytes[..8], &WASM_MAGIC);
        // Contains exported names "add" and "main".
        let lossy = String::from_utf8_lossy(&bytes);
        assert!(lossy.contains("add"));
        assert!(lossy.contains("main"));
    }

    #[test]
    fn rejects_host_builtins_and_extern_c_on_wasm32() {
        let fs_prog = Program {
            source_file: "fs.krl".to_string(),
            string_table: Vec::new(),
            structs: Vec::new(),
            has_limits: false,
            extern_funs: Vec::new(),
            functions: vec![mk_fn(
                "main",
                vec![],
                ValType::Void,
                vec![Instr::ReadFile { err_slot: 0 }, Instr::ReturnVoid],
            )],
        };
        let err = generate_wasm32(&fs_prog).unwrap_err();
        assert!(err.contains("read_file") && err.contains("wasm32"), "{err}");

        let net_prog = Program {
            source_file: "net.krl".to_string(),
            string_table: Vec::new(),
            structs: Vec::new(),
            has_limits: false,
            extern_funs: Vec::new(),
            functions: vec![mk_fn(
                "main",
                vec![],
                ValType::Void,
                vec![Instr::HttpGet { err_slot: 0 }, Instr::ReturnVoid],
            )],
        };
        let err = generate_wasm32(&net_prog).unwrap_err();
        assert!(err.contains("http_get") && err.contains("wasm32"), "{err}");

        let ffi_prog = Program {
            source_file: "ffi.krl".to_string(),
            string_table: Vec::new(),
            structs: Vec::new(),
            has_limits: false,
            extern_funs: vec![ir::ExternFunIr {
                name: "strlen".to_string(),
                params: vec![ValType::Str],
                ret: ValType::Int,
            }],
            functions: vec![],
        };
        let err = generate_wasm32(&ffi_prog).unwrap_err();
        assert!(
            err.contains("extern \"C\"") && err.contains("wasm32"),
            "{err}"
        );
    }
}
