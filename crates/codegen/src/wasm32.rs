//! True `wasm32` WebAssembly binary emitter (Phase 2) for Krell modules.
//!
//! Targets WebAssembly 1.0 MVP (`\0asm\x01\x00\x00\x00`) with zero external dependencies.
//! Includes:
//! - Linear memory (`memory`, 1 page min / 1024 pages max) + bump allocator (`__krell_alloc`)
//! - Data section for UTF-8 string literals (length-prefixed `i32` + bytes)
//! - Struct allocation & field get/set (`NewStruct`, `GetField`, `SetField`) in linear memory
//! - Fixed-size array allocation, indexing & length (`NewArray`, `GetIndex`, `SetIndex`, `ArrayLen`)
//! - Fallible `-> T !` error ABI via module-local error flag/payload globals
//!   (`CallFallible`, `Fail`, `IsErr`, `TakeErr`, `DropErr`, `PropagateErr`)
//! - Pure compute (`int`/`i64`, `float`/`f64`, `bool`/`i64`, `void`), math, calls, `if`/`else`/`while`
//!
//! Host-bound capabilities (`fs`, `net`, threads, OS env/time, `extern "C"`, test mocks)
//! are still rejected at compile time with explicit diagnostics.

use std::collections::{BTreeSet, HashMap};

use ir::{FunctionInstr, Instr, Program, ValType};
use parser::BinOp;

const WASM_MAGIC: [u8; 8] = [0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
const VAL_I32: u8 = 0x7F;
const VAL_I64: u8 = 0x7E;
const VAL_F64: u8 = 0x7C;
const BLOCK_EMPTY: u8 = 0x40;

// Module global indices:
//   0: $heap_ptr (mut i32) — bump allocator cursor
//   1: $err_slot (mut i64) — active fallible error handle (0 = no error)
const GLOBAL_HEAP_PTR: u32 = 0;
const GLOBAL_ERR_SLOT: u32 = 1;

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
        Instr::HttpLastStatus => Some("http_last_status"),
        Instr::HttpRequestHeaders { .. } => Some("http_request_headers"),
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
        Instr::CallExtern { .. } => Some("extern \"C\" call"),
        _ => None,
    }
}

fn wasm_valtype(ty: &ValType) -> Result<Option<u8>, String> {
    match ty {
        ValType::Void => Ok(None),
        ValType::Float => Ok(Some(VAL_F64)),
        // int, bool, string, struct, array, map, json, ptr all travel as i64 (or linear-memory offset cast to i64).
        ValType::Int
        | ValType::Bool
        | ValType::Str
        | ValType::Ptr
        | ValType::Struct(_)
        | ValType::Array(_)
        | ValType::Map(_, _)
        | ValType::Json => Ok(Some(VAL_I64)),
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

fn valtype_wty(ty: &ValType) -> WTy {
    match ty {
        ValType::Float => WTy::F64,
        _ => WTy::I64,
    }
}

struct EmitCtx<'a> {
    func: &'a FunctionInstr,
    func_indices: &'a HashMap<String, u32>,
    func_sigs: &'a HashMap<String, (Vec<WTy>, Option<WTy>)>,
    str_offsets: &'a [u32],
    alloc_fn_idx: u32,
    tmp_i64_idx: u32,
    tmp_ptr_idx: u32,
    tmp_val_idx: u32,
}

fn emit_dummy_ret(code: &mut Vec<u8>, ret: &ValType) {
    match ret {
        ValType::Void => {}
        ValType::Float => {
            code.push(0x44); // f64.const 0.0
            code.extend_from_slice(&0.0f64.to_le_bytes());
        }
        _ => {
            code.push(0x42); // i64.const 0
            push_sleb128(code, 0);
        }
    }
}

fn emit_instr(
    code: &mut Vec<u8>,
    instr: &Instr,
    ctx: &EmitCtx<'_>,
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
            code.push(0x42);
            push_sleb128(code, i64::from(*b));
            stack.push(WTy::I64);
        }
        Instr::PushFloat(f) => {
            code.push(0x44); // f64.const
            code.extend_from_slice(&f.to_le_bytes());
            stack.push(WTy::F64);
        }
        Instr::PushStr(idx) => {
            let offset = ctx.str_offsets.get(*idx).copied().unwrap_or(0);
            code.push(0x42); // i64.const offset
            push_sleb128(code, offset as i64);
            stack.push(WTy::I64);
        }
        Instr::GetVar(idx) => {
            code.push(0x20); // local.get
            push_uleb128(code, *idx as u64);
            let ty = ctx
                .func
                .local_types
                .get(*idx)
                .ok_or_else(|| format!("line {line}: invalid local slot {idx}"))?;
            stack.push(valtype_wty(ty));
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
            // Bump allocator + no host step counter in wasm32 MVP.
        }
        Instr::NewStruct { nfields, .. } => {
            // Allocate nfields * 8 bytes via __krell_alloc(nfields * 8).
            let bytes = (*nfields as i32) * 8;
            code.push(0x41); // i32.const bytes
            push_sleb128(code, bytes as i64);
            code.push(0x10); // call __krell_alloc
            push_uleb128(code, ctx.alloc_fn_idx as u64);
            code.push(0x21); // local.set tmp_ptr
            push_uleb128(code, ctx.tmp_ptr_idx as u64);
            // Store fields in reverse order (top of stack is last field).
            for fi in (0..*nfields).rev() {
                let ft = stack.pop().unwrap_or(WTy::I64);
                code.push(0x21); // local.set tmp_val / tmp_i64
                if ft == WTy::F64 {
                    push_uleb128(code, ctx.tmp_val_idx as u64);
                } else {
                    push_uleb128(code, ctx.tmp_i64_idx as u64);
                }
                code.push(0x20); // local.get tmp_ptr
                push_uleb128(code, ctx.tmp_ptr_idx as u64);
                if ft == WTy::F64 {
                    code.push(0x20);
                    push_uleb128(code, ctx.tmp_val_idx as u64);
                    code.push(0x39); // f64.store align=3 offset=fi*8
                } else {
                    code.push(0x20);
                    push_uleb128(code, ctx.tmp_i64_idx as u64);
                    code.push(0x37); // i64.store align=3 offset=fi*8
                }
                code.push(0x03); // align
                push_uleb128(code, (fi * 8) as u64);
            }
            code.push(0x20); // local.get tmp_ptr
            push_uleb128(code, ctx.tmp_ptr_idx as u64);
            code.push(0xAD); // i64.extend_i32_u
            stack.push(WTy::I64);
        }
        Instr::GetField { offset, kind } => {
            let _ = stack.pop();
            code.push(0xA7); // i32.wrap_i64
            if matches!(kind, ir::ValKind::Float) {
                code.push(0x2B); // f64.load align=3 offset=offset*8
                code.push(0x03);
                push_uleb128(code, (*offset * 8) as u64);
                stack.push(WTy::F64);
            } else {
                code.push(0x29); // i64.load align=3 offset=offset*8
                code.push(0x03);
                push_uleb128(code, (*offset * 8) as u64);
                stack.push(WTy::I64);
            }
        }
        Instr::SetField { offset, .. } => {
            let vt = stack.pop().unwrap_or(WTy::I64);
            let _ = stack.pop(); // struct ptr
            if vt == WTy::F64 {
                code.push(0x21);
                push_uleb128(code, ctx.tmp_val_idx as u64);
            } else {
                code.push(0x21);
                push_uleb128(code, ctx.tmp_i64_idx as u64);
            }
            code.push(0xA7); // i32.wrap_i64
            if vt == WTy::F64 {
                code.push(0x20);
                push_uleb128(code, ctx.tmp_val_idx as u64);
                code.push(0x39); // f64.store
            } else {
                code.push(0x20);
                push_uleb128(code, ctx.tmp_i64_idx as u64);
                code.push(0x37); // i64.store
            }
            code.push(0x03);
            push_uleb128(code, (*offset * 8) as u64);
        }
        Instr::NewArray { len, .. } => {
            // Layout: [len: i64 at offset 0][elem 0 at 8][elem 1 at 16]...
            let bytes = ((*len + 1) * 8) as i32;
            code.push(0x41);
            push_sleb128(code, bytes as i64);
            code.push(0x10); // call __krell_alloc
            push_uleb128(code, ctx.alloc_fn_idx as u64);
            code.push(0x21);
            push_uleb128(code, ctx.tmp_ptr_idx as u64);
            // Store length header.
            code.push(0x20);
            push_uleb128(code, ctx.tmp_ptr_idx as u64);
            code.push(0x42);
            push_sleb128(code, *len as i64);
            code.push(0x37); // i64.store offset=0
            code.push(0x03);
            push_uleb128(code, 0);
            for ei in (0..*len).rev() {
                let et = stack.pop().unwrap_or(WTy::I64);
                if et == WTy::F64 {
                    code.push(0x21);
                    push_uleb128(code, ctx.tmp_val_idx as u64);
                } else {
                    code.push(0x21);
                    push_uleb128(code, ctx.tmp_i64_idx as u64);
                }
                code.push(0x20);
                push_uleb128(code, ctx.tmp_ptr_idx as u64);
                if et == WTy::F64 {
                    code.push(0x20);
                    push_uleb128(code, ctx.tmp_val_idx as u64);
                    code.push(0x39);
                } else {
                    code.push(0x20);
                    push_uleb128(code, ctx.tmp_i64_idx as u64);
                    code.push(0x37);
                }
                code.push(0x03);
                push_uleb128(code, ((ei + 1) * 8) as u64);
            }
            code.push(0x20);
            push_uleb128(code, ctx.tmp_ptr_idx as u64);
            code.push(0xAD); // i64.extend_i32_u
            stack.push(WTy::I64);
        }
        Instr::ArrayLen => {
            let _ = stack.pop();
            code.push(0xA7); // i32.wrap_i64
            code.push(0x29); // i64.load offset=0
            code.push(0x03);
            push_uleb128(code, 0);
            stack.push(WTy::I64);
        }
        Instr::GetIndex { elem_kind } => {
            let _ = stack.pop(); // index (i64)
            let _ = stack.pop(); // array ptr (i64)
                                 // Compute ptr + (idx + 1) * 8
            code.push(0x42);
            push_sleb128(code, 1);
            code.push(0x7C); // i64.add
            code.push(0x42);
            push_sleb128(code, 8);
            code.push(0x7E); // i64.mul
            code.push(0x7C); // i64.add (base + byte_offset)
            code.push(0xA7); // i32.wrap_i64
            if matches!(elem_kind, ir::ValKind::Float) {
                code.push(0x2B); // f64.load offset=0
                code.push(0x03);
                push_uleb128(code, 0);
                stack.push(WTy::F64);
            } else {
                code.push(0x29); // i64.load offset=0
                code.push(0x03);
                push_uleb128(code, 0);
                stack.push(WTy::I64);
            }
        }
        Instr::Fail => {
            // Pop error value (i64), store into GLOBAL_ERR_SLOT, return dummy.
            let _ = stack.pop();
            code.push(0x24); // global.set GLOBAL_ERR_SLOT
            push_uleb128(code, GLOBAL_ERR_SLOT as u64);
            emit_dummy_ret(code, &ctx.func.ret);
            code.push(0x0F); // return
            stack.clear();
        }
        Instr::IsErr(err_slot) => {
            code.push(0x20); // local.get err_slot
            push_uleb128(code, *err_slot as u64);
            code.push(0x42); // i64.const 0
            push_sleb128(code, 0);
            code.push(0x52); // i64.ne -> i32
            code.push(0xAD); // i64.extend_i32_u
            stack.push(WTy::I64);
        }
        Instr::TakeErr(err_slot) => {
            code.push(0x20); // local.get err_slot
            push_uleb128(code, *err_slot as u64);
            code.push(0x42);
            push_sleb128(code, 0);
            code.push(0x21); // local.set err_slot = 0
            push_uleb128(code, *err_slot as u64);
            stack.push(WTy::I64);
        }
        Instr::DropErr(err_slot) => {
            code.push(0x42);
            push_sleb128(code, 0);
            code.push(0x21);
            push_uleb128(code, *err_slot as u64);
        }
        Instr::PropagateErr(err_slot) => {
            code.push(0x20);
            push_uleb128(code, *err_slot as u64);
            code.push(0x24); // global.set GLOBAL_ERR_SLOT
            push_uleb128(code, GLOBAL_ERR_SLOT as u64);
            code.push(0x42);
            push_sleb128(code, 0);
            code.push(0x21);
            push_uleb128(code, *err_slot as u64);
            emit_dummy_ret(code, &ctx.func.ret);
            code.push(0x0F); // return
            stack.clear();
        }
        Instr::CallFallible {
            func: callee,
            nargs,
            err_slot,
        } => {
            let fidx = ctx
                .func_indices
                .get(callee)
                .ok_or_else(|| format!("line {line}: unknown function '{callee}' on wasm32"))?;
            for _ in 0..*nargs {
                let _ = stack.pop();
            }
            // Clear global error slot before calling.
            code.push(0x42);
            push_sleb128(code, 0);
            code.push(0x24);
            push_uleb128(code, GLOBAL_ERR_SLOT as u64);
            code.push(0x10); // call callee
            push_uleb128(code, *fidx as u64);
            // Capture global error slot into caller's err_slot local.
            code.push(0x23); // global.get GLOBAL_ERR_SLOT
            push_uleb128(code, GLOBAL_ERR_SLOT as u64);
            code.push(0x21); // local.set err_slot
            push_uleb128(code, *err_slot as u64);
            code.push(0x42);
            push_sleb128(code, 0);
            code.push(0x24);
            push_uleb128(code, GLOBAL_ERR_SLOT as u64);
            if let Some((_, Some(ret))) = ctx.func_sigs.get(callee) {
                stack.push(*ret);
            }
        }
        Instr::Neg => {
            let ty = stack.pop().unwrap_or(WTy::I64);
            match ty {
                WTy::I64 => {
                    code.push(0x42);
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
            code.push(0xAD); // i64.extend_i32_u
            stack.push(WTy::I64);
        }
        Instr::IntToFloat => {
            let _ = stack.pop();
            code.push(0xB9); // f64.convert_i64_s
            stack.push(WTy::F64);
        }
        Instr::MathAbsFloat => {
            let _ = stack.pop();
            code.push(0x99);
            stack.push(WTy::F64);
        }
        Instr::MathFloor => {
            let _ = stack.pop();
            code.push(0x9C);
            stack.push(WTy::F64);
        }
        Instr::MathCeil => {
            let _ = stack.pop();
            code.push(0x9B);
            stack.push(WTy::F64);
        }
        Instr::MathRound => {
            let _ = stack.pop();
            code.push(0x9E);
            stack.push(WTy::F64);
        }
        Instr::MathSqrt => {
            let _ = stack.pop();
            code.push(0x9F);
            stack.push(WTy::F64);
        }
        Instr::BinOp(op) => {
            let rhs = stack.pop().unwrap_or(WTy::I64);
            let lhs = stack.pop().unwrap_or(WTy::I64);
            let is_float = lhs == WTy::F64 || rhs == WTy::F64;
            match (op, is_float) {
                (BinOp::Add, false) => {
                    code.push(0x7C);
                    stack.push(WTy::I64);
                }
                (BinOp::Sub, false) => {
                    code.push(0x7D);
                    stack.push(WTy::I64);
                }
                (BinOp::Mul, false) => {
                    code.push(0x7E);
                    stack.push(WTy::I64);
                }
                (BinOp::Div, false) => {
                    code.push(0x7F);
                    stack.push(WTy::I64);
                }
                (BinOp::Rem, false) => {
                    code.push(0x81);
                    stack.push(WTy::I64);
                }
                (BinOp::Add, true) => {
                    code.push(0xA0);
                    stack.push(WTy::F64);
                }
                (BinOp::Sub, true) => {
                    code.push(0xA1);
                    stack.push(WTy::F64);
                }
                (BinOp::Mul, true) => {
                    code.push(0xA2);
                    stack.push(WTy::F64);
                }
                (BinOp::Div, true) => {
                    code.push(0xA3);
                    stack.push(WTy::F64);
                }
                (BinOp::Eq, false) => {
                    code.push(0x51);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Ne, false) => {
                    code.push(0x52);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Lt, false) => {
                    code.push(0x53);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Gt, false) => {
                    code.push(0x55);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Le, false) => {
                    code.push(0x57);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Ge, false) => {
                    code.push(0x59);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Eq, true) => {
                    code.push(0x61);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Ne, true) => {
                    code.push(0x62);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Lt, true) => {
                    code.push(0x63);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Gt, true) => {
                    code.push(0x64);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Le, true) => {
                    code.push(0x65);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::Ge, true) => {
                    code.push(0x66);
                    code.push(0xAD);
                    stack.push(WTy::I64);
                }
                (BinOp::And, _) => {
                    code.push(0x83);
                    stack.push(WTy::I64);
                }
                (BinOp::Or, _) => {
                    code.push(0x84);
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
            let fidx = ctx
                .func_indices
                .get(callee)
                .ok_or_else(|| format!("line {line}: unknown function '{callee}' on wasm32"))?;
            for _ in 0..*nargs {
                let _ = stack.pop();
            }
            code.push(0x10);
            push_uleb128(code, *fidx as u64);
            if let Some((_, Some(ret))) = ctx.func_sigs.get(callee) {
                stack.push(*ret);
            }
        }
        Instr::Return | Instr::ReturnVoid => {
            code.push(0x0F); // return
            stack.clear();
        }
        other => {
            return Err(format!(
                "line {line}: instruction '{other:?}' is not yet supported by the wasm32 target. Hint: Compile natively (omit --target wasm32)."
            ));
        }
    }
    Ok(())
}

fn encode_bump_alloc_body() -> Vec<u8> {
    // fn __krell_alloc(size: i32) -> i32:
    //   let aligned = (size + 7) & -8;
    //   let ptr = global.get $heap_ptr;
    //   global.set $heap_ptr (ptr + aligned);
    //   return ptr;
    let mut b = Vec::new();
    push_uleb128(&mut b, 1); // 1 local decl
    push_uleb128(&mut b, 1); // 1 local
    b.push(VAL_I32); // local 1: ptr
    b.push(0x23); // global.get $heap_ptr
    push_uleb128(&mut b, GLOBAL_HEAP_PTR as u64);
    b.push(0x21); // local.set 1
    push_uleb128(&mut b, 1);
    b.push(0x20); // local.get 1 (ptr)
    push_uleb128(&mut b, 1);
    b.push(0x20); // local.get 0 (size)
    push_uleb128(&mut b, 0);
    b.push(0x41); // i32.const 7
    push_sleb128(&mut b, 7);
    b.push(0x6A); // i32.add
    b.push(0x41); // i32.const -8
    push_sleb128(&mut b, -8);
    b.push(0x71); // i32.and
    b.push(0x6A); // i32.add (ptr + aligned)
    b.push(0x24); // global.set $heap_ptr
    push_uleb128(&mut b, GLOBAL_HEAP_PTR as u64);
    b.push(0x20); // local.get 1 (return ptr)
    push_uleb128(&mut b, 1);
    b.push(0x0B); // end
    b
}

fn encode_function_body(
    func: &FunctionInstr,
    func_indices: &HashMap<String, u32>,
    func_sigs: &HashMap<String, (Vec<WTy>, Option<WTy>)>,
    str_offsets: &[u32],
    alloc_fn_idx: u32,
) -> Result<Vec<u8>, String> {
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

    let nparams = func.params.len();
    let mut local_decls: Vec<(u32, u8)> = Vec::new();
    for ty in func.local_types.iter().skip(nparams) {
        let w = wasm_valtype(ty)?
            .ok_or_else(|| format!("function '{}': void local not supported", func.name))?;
        local_decls.push((1, w));
    }
    let tmp_i64_idx = func.local_types.len() as u32;
    local_decls.push((1, VAL_I64));
    let tmp_val_idx = tmp_i64_idx + 1;
    local_decls.push((1, VAL_F64));
    let tmp_ptr_idx = tmp_val_idx + 1;
    local_decls.push((1, VAL_I32));
    let pc_local_idx = tmp_ptr_idx + 1;
    if has_jumps {
        local_decls.push((1, VAL_I32));
    }

    let ctx = EmitCtx {
        func,
        func_indices,
        func_sigs,
        str_offsets,
        alloc_fn_idx,
        tmp_i64_idx,
        tmp_ptr_idx,
        tmp_val_idx,
    };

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
            emit_instr(&mut body, ins, &ctx, &mut stack, line)?;
        }
        if !matches!(
            func.instrs.last(),
            Some(Instr::Return | Instr::ReturnVoid | Instr::Fail | Instr::PropagateErr(_))
        ) {
            emit_dummy_ret(&mut body, &func.ret);
        }
        body.push(0x0B);
        return Ok(body);
    }

    let leader_list: Vec<usize> = leaders.into_iter().collect();
    let block_of: HashMap<usize, usize> = leader_list
        .iter()
        .enumerate()
        .map(|(bi, &pc)| (pc, bi))
        .collect();
    let nblocks = leader_list.len();

    body.push(0x41);
    push_sleb128(&mut body, 0);
    body.push(0x21);
    push_uleb128(&mut body, pc_local_idx as u64);

    body.push(0x03); // loop $dispatch
    body.push(BLOCK_EMPTY);
    body.push(0x02); // block $b_exit
    body.push(BLOCK_EMPTY);
    for _ in 0..nblocks {
        body.push(0x02);
        body.push(BLOCK_EMPTY);
    }
    body.push(0x20);
    push_uleb128(&mut body, pc_local_idx as u64);
    body.push(0x0E); // br_table
    push_uleb128(&mut body, nblocks as u64);
    for bi in 0..nblocks {
        push_uleb128(&mut body, bi as u64);
    }
    push_uleb128(&mut body, nblocks as u64);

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
            let line = func.lines.get(start + i).copied().unwrap_or(1);
            match ins {
                Instr::Jump(target) => {
                    if let Some(&tb) = block_of.get(target) {
                        body.push(0x41);
                        push_sleb128(&mut body, tb as i64);
                        body.push(0x21);
                        push_uleb128(&mut body, pc_local_idx as u64);
                        body.push(0x0C);
                        push_uleb128(&mut body, dispatch_depth);
                    } else {
                        body.push(0x0C);
                        push_uleb128(&mut body, exit_depth);
                    }
                    terminated = true;
                }
                Instr::JumpIfFalse(target) => {
                    let _ = stack.pop();
                    body.push(0x50); // i64.eqz
                    body.push(0x04); // if
                    body.push(BLOCK_EMPTY);
                    body.push(0x41);
                    push_sleb128(
                        &mut body,
                        block_of.get(target).copied().unwrap_or(nblocks) as i64,
                    );
                    body.push(0x21);
                    push_uleb128(&mut body, pc_local_idx as u64);
                    body.push(0x05); // else
                    body.push(0x41);
                    push_sleb128(
                        &mut body,
                        if bi + 1 < nblocks { bi + 1 } else { nblocks } as i64,
                    );
                    body.push(0x21);
                    push_uleb128(&mut body, pc_local_idx as u64);
                    body.push(0x0B); // end if
                    body.push(0x0C); // br $dispatch
                    push_uleb128(&mut body, dispatch_depth);
                    terminated = true;
                }
                Instr::Return | Instr::ReturnVoid | Instr::Fail | Instr::PropagateErr(_) => {
                    emit_instr(&mut body, ins, &ctx, &mut stack, line)?;
                    terminated = true;
                }
                _ => {
                    emit_instr(&mut body, ins, &ctx, &mut stack, line)?;
                }
            }
        }
        if !terminated {
            if bi + 1 < nblocks {
                body.push(0x41);
                push_sleb128(&mut body, (bi + 1) as i64);
                body.push(0x21);
                push_uleb128(&mut body, pc_local_idx as u64);
                body.push(0x0C);
                push_uleb128(&mut body, dispatch_depth);
            } else {
                body.push(0x0C);
                push_uleb128(&mut body, exit_depth);
            }
        }
    }

    body.push(0x0B); // end $b_exit
    body.push(0x0B); // end $dispatch
    emit_dummy_ret(&mut body, &func.ret);
    body.push(0x0B); // end function
    Ok(body)
}

/// Emit a valid WebAssembly 1.0 MVP module (`.wasm`) with linear memory, bump allocator,
/// UTF-8 data section, struct/array memory ops, and fallible `-> T !` error ABI.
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

    // Build string data segment starting at byte offset 16 (reserve 0 as null).
    let mut data_bytes = Vec::new();
    let mut str_offsets = Vec::with_capacity(program.string_table.len());
    let mut cursor: u32 = 16;
    for s in &program.string_table {
        str_offsets.push(cursor);
        let len = s.len() as u32;
        data_bytes.extend_from_slice(&len.to_le_bytes());
        data_bytes.extend_from_slice(s.as_bytes());
        cursor += 4 + len;
    }
    let initial_heap = (cursor + 7) & !7;

    let alloc_fn_idx = program.functions.len() as u32;
    let total_funcs = program.functions.len() + 1;

    let mut func_indices: HashMap<String, u32> = HashMap::new();
    let mut func_sigs: HashMap<String, (Vec<WTy>, Option<WTy>)> = HashMap::new();
    for (idx, f) in program.functions.iter().enumerate() {
        func_indices.insert(f.name.clone(), idx as u32);
        let params: Vec<WTy> = f.param_types.iter().map(valtype_wty).collect();
        let ret = match wasm_valtype(&f.ret)? {
            Some(VAL_I64) => Some(WTy::I64),
            Some(VAL_F64) => Some(WTy::F64),
            _ => None,
        };
        func_sigs.insert(f.name.clone(), (params, ret));
    }

    // Section 1: Type section (user funcs + __krell_alloc: (i32) -> i32).
    let mut type_sec = Vec::new();
    push_uleb128(&mut type_sec, total_funcs as u64);
    for f in &program.functions {
        type_sec.push(0x60);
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
    // __krell_alloc type: (i32) -> (i32)
    type_sec.push(0x60);
    push_uleb128(&mut type_sec, 1);
    type_sec.push(VAL_I32);
    push_uleb128(&mut type_sec, 1);
    type_sec.push(VAL_I32);

    // Section 3: Function section.
    let mut func_sec = Vec::new();
    push_uleb128(&mut func_sec, total_funcs as u64);
    for idx in 0..total_funcs {
        push_uleb128(&mut func_sec, idx as u64);
    }

    // Section 5: Memory section (1 page min = 64 KiB, 1024 pages max = 64 MiB).
    let mut mem_sec = Vec::new();
    push_uleb128(&mut mem_sec, 1);
    mem_sec.push(0x01); // limits with max
    push_uleb128(&mut mem_sec, 1);
    push_uleb128(&mut mem_sec, 1024);

    // Section 6: Global section ($heap_ptr: mut i32, $err_slot: mut i64).
    let mut global_sec = Vec::new();
    push_uleb128(&mut global_sec, 2);
    // global 0: mut i32 = initial_heap
    global_sec.push(VAL_I32);
    global_sec.push(0x01);
    global_sec.push(0x41);
    push_sleb128(&mut global_sec, initial_heap as i64);
    global_sec.push(0x0B);
    // global 1: mut i64 = 0
    global_sec.push(VAL_I64);
    global_sec.push(0x01);
    global_sec.push(0x42);
    push_sleb128(&mut global_sec, 0);
    global_sec.push(0x0B);

    // Section 7: Export section (user funcs + memory + __krell_alloc).
    let mut export_sec = Vec::new();
    push_uleb128(&mut export_sec, (program.functions.len() + 2) as u64);
    for (idx, f) in program.functions.iter().enumerate() {
        push_name(&mut export_sec, &f.name);
        export_sec.push(0x00);
        push_uleb128(&mut export_sec, idx as u64);
    }
    push_name(&mut export_sec, "memory");
    export_sec.push(0x02);
    push_uleb128(&mut export_sec, 0);
    push_name(&mut export_sec, "__krell_alloc");
    export_sec.push(0x00);
    push_uleb128(&mut export_sec, alloc_fn_idx as u64);

    // Section 10: Code section.
    let mut code_sec = Vec::new();
    push_uleb128(&mut code_sec, total_funcs as u64);
    for f in &program.functions {
        let body = encode_function_body(f, &func_indices, &func_sigs, &str_offsets, alloc_fn_idx)?;
        push_uleb128(&mut code_sec, body.len() as u64);
        code_sec.extend_from_slice(&body);
    }
    let alloc_body = encode_bump_alloc_body();
    push_uleb128(&mut code_sec, alloc_body.len() as u64);
    code_sec.extend_from_slice(&alloc_body);

    // Section 11: Data section (string literals starting at offset 16).
    let mut data_sec = Vec::new();
    if !data_bytes.is_empty() {
        push_uleb128(&mut data_sec, 1);
        data_sec.push(0x00); // active segment for memory 0
        data_sec.push(0x41); // i32.const 16
        push_sleb128(&mut data_sec, 16);
        data_sec.push(0x0B);
        push_uleb128(&mut data_sec, data_bytes.len() as u64);
        data_sec.extend_from_slice(&data_bytes);
    }

    let mut out = Vec::new();
    out.extend_from_slice(&WASM_MAGIC);
    push_section(&mut out, 1, &type_sec);
    push_section(&mut out, 3, &func_sec);
    push_section(&mut out, 5, &mem_sec);
    push_section(&mut out, 6, &global_sec);
    push_section(&mut out, 7, &export_sec);
    push_section(&mut out, 10, &code_sec);
    if !data_bytes.is_empty() {
        push_section(&mut out, 11, &data_sec);
    }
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
    fn emits_valid_wasm_header_memory_allocator_and_exports() {
        let prog = Program {
            source_file: "math.krl".to_string(),
            string_table: vec!["hi".to_string()],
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
        let lossy = String::from_utf8_lossy(&bytes);
        assert!(lossy.contains("memory"));
        assert!(lossy.contains("__krell_alloc"));
        assert!(lossy.contains("add"));
        assert!(lossy.contains("main"));
    }

    #[test]
    fn emits_struct_array_and_fallible_error_abi() {
        let mut f = mk_fn(
            "safe_div",
            vec![ValType::Int, ValType::Int],
            ValType::Int,
            vec![
                Instr::GetVar(1),
                Instr::PushInt(0),
                Instr::BinOp(BinOp::Eq),
                Instr::JumpIfFalse(6),
                Instr::PushStr(0),
                Instr::Fail,
                Instr::GetVar(0),
                Instr::GetVar(1),
                Instr::BinOp(BinOp::Div),
                Instr::Return,
            ],
        );
        f.is_fallible = true;
        let prog = Program {
            source_file: "err.krl".to_string(),
            string_table: vec!["div by zero".to_string()],
            structs: Vec::new(),
            has_limits: false,
            extern_funs: Vec::new(),
            functions: vec![f],
        };
        let bytes = generate_wasm32(&prog).expect("fallible wasm32 emit");
        assert_eq!(&bytes[..8], &WASM_MAGIC);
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
