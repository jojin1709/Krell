//! True `wasm32` / `wasi` WebAssembly binary emitter (Milestone A).
//!
//! Targets WebAssembly 1.0 MVP (`\0asm\x01\x00\x00\x00`) with zero external dependencies.
//! Supports:
//! - Linear memory (`memory`, 1..=1024 pages) + overflow-checked `__krell_alloc` with `memory.grow`
//! - Data section for UTF-8 string literals (length-prefixed `u32` + bytes)
//! - String concatenation (`Concat`) via `__krell_str_concat`
//! - Struct allocation & field get/set (`NewStruct`, `GetField`, `SetField`)
//! - Array allocation, bounds-checked `GetIndex`/`SetIndex`, and `ArrayLen`
//! - Open-addressed hash maps (`NewMap`, `MapSet`, `MapGet`, `MapHas`, `MapLen`, `MapRemove`)
//!   with FNV-1a / SplitMix64 hashing, tombstones, and 0.70 load-factor resizing
//! - Fallible `-> T !` error ABI via `$err_slot` global
//! - Optional `--target wasi` importing `wasi_snapshot_preview1::fd_write` for `say()`
//!
//! Host-bound capabilities (`fs`, `net`, threads, OS env/time, `extern "C"`, test mocks)
//! are rejected at compile time with explicit diagnostics.

use std::collections::{BTreeSet, HashMap};

use ir::{FunctionInstr, Instr, Program, ValKind, ValType};
use parser::BinOp;

use crate::wasm32_rt::{self, push_sleb128, push_uleb128, BLOCK_EMPTY, VAL_I32, VAL_I64};

const WASM_MAGIC: [u8; 8] = [0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
const VAL_F64: u8 = 0x7C;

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

fn wasm_valtype(ty: &ValType) -> Option<u8> {
    match ty {
        ValType::Void => None,
        ValType::Float => Some(VAL_F64),
        _ => Some(VAL_I64),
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
    Int,
    Bool,
    Str,
    Heap,
    F64,
}

impl WTy {
    fn is_f64(self) -> bool {
        matches!(self, WTy::F64)
    }
}

fn valtype_wty(ty: &ValType) -> WTy {
    match ty {
        ValType::Float => WTy::F64,
        ValType::Bool => WTy::Bool,
        ValType::Str => WTy::Str,
        ValType::Int | ValType::Ptr | ValType::Void => WTy::Int,
        ValType::Struct(_) | ValType::Array(_) | ValType::Map(_, _) | ValType::Json => WTy::Heap,
    }
}

struct RtFns {
    alloc: u32,
    concat: u32,
    map_new: u32,
    map_set: u32,
    map_get: u32,
    map_has: u32,
    map_remove: u32,
    wasi_say_str: Option<u32>,
    wasi_say_int: Option<u32>,
    wasi_say_bool: Option<u32>,
    wasi_say_float: Option<u32>,
}

struct EmitCtx<'a> {
    func: &'a FunctionInstr,
    func_indices: &'a HashMap<String, u32>,
    func_sigs: &'a HashMap<String, (Vec<WTy>, Option<WTy>)>,
    str_offsets: &'a [u32],
    rt: &'a RtFns,
    tmp_i64_idx: u32,
    tmp_idx_idx: u32,
    tmp_val_idx: u32,
    tmp_ptr_idx: u32,
    enable_wasi: bool,
}

fn emit_dummy_ret(code: &mut Vec<u8>, ret: &ValType) {
    match ret {
        ValType::Void => {}
        ValType::Float => {
            code.push(0x44);
            code.extend_from_slice(&0.0f64.to_le_bytes());
        }
        _ => {
            code.push(0x42);
            push_sleb128(code, 0);
        }
    }
}

fn emit_bounds_check(code: &mut Vec<u8>, tmp_arr_i64: u32, tmp_idx_i64: u32) {
    // if (idx < 0 || idx >= len) unreachable
    code.push(0x20);
    push_uleb128(code, tmp_idx_i64 as u64);
    code.push(0x42);
    push_sleb128(code, 0);
    code.push(0x53); // i64.lt_s
    code.push(0x04);
    code.push(BLOCK_EMPTY);
    code.push(0x00); // unreachable
    code.push(0x0B);

    code.push(0x20);
    push_uleb128(code, tmp_idx_i64 as u64);
    code.push(0x20);
    push_uleb128(code, tmp_arr_i64 as u64);
    code.push(0xA7); // i32.wrap_i64
    code.push(0x29); // i64.load offset=0 (len)
    code.push(0x03);
    push_uleb128(code, 0);
    code.push(0x59); // i64.ge_s
    code.push(0x04);
    code.push(BLOCK_EMPTY);
    code.push(0x00); // unreachable
    code.push(0x0B);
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
            "line {line}: target 'wasm32' does not support host builtin '{name}'. Hint: Compile natively (omit --target wasm32)."
        ));
    }
    match instr {
        Instr::PushInt(v) => {
            code.push(0x42);
            push_sleb128(code, *v);
            stack.push(WTy::Int);
        }
        Instr::PushBool(b) => {
            code.push(0x42);
            push_sleb128(code, i64::from(*b));
            stack.push(WTy::Bool);
        }
        Instr::PushFloat(f) => {
            code.push(0x44);
            code.extend_from_slice(&f.to_le_bytes());
            stack.push(WTy::F64);
        }
        Instr::PushStr(idx) => {
            let offset = ctx.str_offsets.get(*idx).copied().unwrap_or(0);
            code.push(0x42);
            push_sleb128(code, offset as i64);
            stack.push(WTy::Str);
        }
        Instr::Concat => {
            let _ = stack.pop();
            let _ = stack.pop();
            code.push(0x10);
            push_uleb128(code, ctx.rt.concat as u64);
            stack.push(WTy::Str);
        }
        Instr::GetVar(idx) => {
            code.push(0x20);
            push_uleb128(code, *idx as u64);
            let ty = ctx
                .func
                .local_types
                .get(*idx)
                .ok_or_else(|| format!("line {line}: invalid local slot {idx}"))?;
            stack.push(valtype_wty(ty));
        }
        Instr::SetVar(idx) => {
            code.push(0x21);
            push_uleb128(code, *idx as u64);
            let _ = stack.pop();
        }
        Instr::Pop => {
            code.push(0x1A);
            let _ = stack.pop();
        }
        Instr::ReleaseVar(_) | Instr::StepCheck => {}
        Instr::NewStruct { nfields, .. } => {
            let bytes = (*nfields as i32) * 8;
            code.push(0x41);
            push_sleb128(code, bytes as i64);
            code.push(0x10);
            push_uleb128(code, ctx.rt.alloc as u64);
            code.push(0x21);
            push_uleb128(code, ctx.tmp_ptr_idx as u64);
            for fi in (0..*nfields).rev() {
                let ft = stack.pop().unwrap_or(WTy::Int);
                let tmp = if ft.is_f64() {
                    ctx.tmp_val_idx
                } else {
                    ctx.tmp_i64_idx
                };
                code.push(0x21);
                push_uleb128(code, tmp as u64);
                code.push(0x20);
                push_uleb128(code, ctx.tmp_ptr_idx as u64);
                code.push(0x20);
                push_uleb128(code, tmp as u64);
                code.push(if ft.is_f64() { 0x39 } else { 0x37 });
                code.push(0x03);
                push_uleb128(code, (fi * 8) as u64);
            }
            code.push(0x20);
            push_uleb128(code, ctx.tmp_ptr_idx as u64);
            code.push(0xAD);
            stack.push(WTy::Heap);
        }
        Instr::GetField { offset, kind } => {
            let _ = stack.pop();
            code.push(0xA7);
            match kind {
                ValKind::Float => {
                    code.push(0x2B);
                    code.push(0x03);
                    push_uleb128(code, (*offset * 8) as u64);
                    stack.push(WTy::F64);
                }
                ValKind::Bool => {
                    code.push(0x29);
                    code.push(0x03);
                    push_uleb128(code, (*offset * 8) as u64);
                    stack.push(WTy::Bool);
                }
                ValKind::Heap => {
                    code.push(0x29);
                    code.push(0x03);
                    push_uleb128(code, (*offset * 8) as u64);
                    stack.push(WTy::Heap);
                }
                ValKind::Int => {
                    code.push(0x29);
                    code.push(0x03);
                    push_uleb128(code, (*offset * 8) as u64);
                    stack.push(WTy::Int);
                }
            }
        }
        Instr::SetField { offset, .. } => {
            let vt = stack.pop().unwrap_or(WTy::Int);
            let _ = stack.pop();
            let tmp = if vt.is_f64() {
                ctx.tmp_val_idx
            } else {
                ctx.tmp_i64_idx
            };
            code.push(0x21);
            push_uleb128(code, tmp as u64);
            code.push(0xA7);
            code.push(0x20);
            push_uleb128(code, tmp as u64);
            code.push(if vt.is_f64() { 0x39 } else { 0x37 });
            code.push(0x03);
            push_uleb128(code, (*offset * 8) as u64);
        }
        Instr::NewArray { len, .. } => {
            let bytes = ((*len + 1) * 8) as i32;
            code.push(0x41);
            push_sleb128(code, bytes as i64);
            code.push(0x10);
            push_uleb128(code, ctx.rt.alloc as u64);
            code.push(0x21);
            push_uleb128(code, ctx.tmp_ptr_idx as u64);
            code.push(0x20);
            push_uleb128(code, ctx.tmp_ptr_idx as u64);
            code.push(0x42);
            push_sleb128(code, *len as i64);
            code.push(0x37);
            code.push(0x03);
            push_uleb128(code, 0);
            for ei in (0..*len).rev() {
                let et = stack.pop().unwrap_or(WTy::Int);
                let tmp = if et.is_f64() {
                    ctx.tmp_val_idx
                } else {
                    ctx.tmp_i64_idx
                };
                code.push(0x21);
                push_uleb128(code, tmp as u64);
                code.push(0x20);
                push_uleb128(code, ctx.tmp_ptr_idx as u64);
                code.push(0x20);
                push_uleb128(code, tmp as u64);
                code.push(if et.is_f64() { 0x39 } else { 0x37 });
                code.push(0x03);
                push_uleb128(code, ((ei + 1) * 8) as u64);
            }
            code.push(0x20);
            push_uleb128(code, ctx.tmp_ptr_idx as u64);
            code.push(0xAD);
            stack.push(WTy::Heap);
        }
        Instr::ArrayLen => {
            let _ = stack.pop();
            code.push(0xA7);
            code.push(0x29);
            code.push(0x03);
            push_uleb128(code, 0);
            stack.push(WTy::Int);
        }
        Instr::GetIndex { elem_kind } => {
            let _ = stack.pop(); // idx
            let _ = stack.pop(); // arr
            code.push(0x21);
            push_uleb128(code, ctx.tmp_idx_idx as u64);
            code.push(0x21);
            push_uleb128(code, ctx.tmp_i64_idx as u64);
            emit_bounds_check(code, ctx.tmp_i64_idx, ctx.tmp_idx_idx);
            code.push(0x20);
            push_uleb128(code, ctx.tmp_i64_idx as u64);
            code.push(0x20);
            push_uleb128(code, ctx.tmp_idx_idx as u64);
            code.push(0x42);
            push_sleb128(code, 1);
            code.push(0x7C);
            code.push(0x42);
            push_sleb128(code, 8);
            code.push(0x7E);
            code.push(0x7C);
            code.push(0xA7);
            if matches!(elem_kind, ValKind::Float) {
                code.push(0x2B);
                code.push(0x03);
                push_uleb128(code, 0);
                stack.push(WTy::F64);
            } else {
                code.push(0x29);
                code.push(0x03);
                push_uleb128(code, 0);
                stack.push(match elem_kind {
                    ValKind::Bool => WTy::Bool,
                    ValKind::Heap => WTy::Heap,
                    _ => WTy::Int,
                });
            }
        }
        Instr::SetIndex { .. } => {
            let vt = stack.pop().unwrap_or(WTy::Int);
            let _ = stack.pop(); // idx
            let _ = stack.pop(); // arr
            if vt == WTy::F64 {
                code.push(0x21);
                push_uleb128(code, ctx.tmp_val_idx as u64);
                code.push(0x21);
                push_uleb128(code, ctx.tmp_idx_idx as u64);
                code.push(0x21);
                push_uleb128(code, ctx.tmp_i64_idx as u64);
            } else {
                // Save val in tmp_val via bitcast f64.reinterpret_i64 so tmp_i64 holds arr!
                code.push(0xBF); // f64.reinterpret_i64
                code.push(0x21);
                push_uleb128(code, ctx.tmp_val_idx as u64);
                code.push(0x21);
                push_uleb128(code, ctx.tmp_idx_idx as u64);
                code.push(0x21);
                push_uleb128(code, ctx.tmp_i64_idx as u64);
            }
            emit_bounds_check(code, ctx.tmp_i64_idx, ctx.tmp_idx_idx);
            code.push(0x20);
            push_uleb128(code, ctx.tmp_i64_idx as u64);
            code.push(0x20);
            push_uleb128(code, ctx.tmp_idx_idx as u64);
            code.push(0x42);
            push_sleb128(code, 1);
            code.push(0x7C);
            code.push(0x42);
            push_sleb128(code, 8);
            code.push(0x7E);
            code.push(0x7C);
            code.push(0xA7);
            code.push(0x20);
            push_uleb128(code, ctx.tmp_val_idx as u64);
            if vt == WTy::F64 {
                code.push(0x39); // f64.store
            } else {
                code.push(0xBD); // i64.reinterpret_f64
                code.push(0x37); // i64.store
            }
            code.push(0x03);
            push_uleb128(code, 0);
        }
        Instr::NewMap {
            len,
            key_kind,
            val_kind,
        } => {
            let cap = (*len * 2).max(16).next_power_of_two() as i32;
            code.push(0x41);
            push_sleb128(code, cap as i64);
            code.push(0x10);
            push_uleb128(code, ctx.rt.map_new as u64);
            code.push(0x21);
            push_uleb128(code, ctx.tmp_i64_idx as u64); // map handle
            let is_str = i64::from(matches!(key_kind, ValKind::Heap));
            let val_is_float = matches!(val_kind, ValKind::Float);
            for _ in 0..*len {
                let _ = stack.pop(); // val
                let _ = stack.pop(); // key
                if val_is_float {
                    code.push(0xBD); // i64.reinterpret_f64
                }
                code.push(0x21);
                push_uleb128(code, ctx.tmp_idx_idx as u64); // val
                code.push(0xBF); // save key in tmp_val
                code.push(0x21);
                push_uleb128(code, ctx.tmp_val_idx as u64);
                code.push(0x20);
                push_uleb128(code, ctx.tmp_i64_idx as u64);
                code.push(0x20);
                push_uleb128(code, ctx.tmp_val_idx as u64);
                code.push(0xBD);
                code.push(0x20);
                push_uleb128(code, ctx.tmp_idx_idx as u64);
                code.push(0x41);
                push_sleb128(code, is_str);
                code.push(0x10);
                push_uleb128(code, ctx.rt.map_set as u64);
            }
            code.push(0x20);
            push_uleb128(code, ctx.tmp_i64_idx as u64);
            stack.push(WTy::Heap);
        }
        Instr::MapSet {
            key_is_heap,
            val_is_heap,
        } => {
            let _ = val_is_heap;
            let vt = stack.pop().unwrap_or(WTy::Int);
            let _ = stack.pop();
            let _ = stack.pop();
            if vt == WTy::F64 {
                code.push(0xBD);
            }
            code.push(0x21);
            push_uleb128(code, ctx.tmp_idx_idx as u64); // val (i64)
            code.push(0xBF);
            code.push(0x21);
            push_uleb128(code, ctx.tmp_val_idx as u64); // key
                                                        // map handle stays on top
            code.push(0x20);
            push_uleb128(code, ctx.tmp_val_idx as u64);
            code.push(0xBD);
            code.push(0x20);
            push_uleb128(code, ctx.tmp_idx_idx as u64);
            code.push(0x41);
            push_sleb128(code, i64::from(*key_is_heap));
            code.push(0x10);
            push_uleb128(code, ctx.rt.map_set as u64);
        }
        Instr::MapGet {
            key_is_heap,
            val_kind,
            err_slot,
        } => {
            let _ = stack.pop();
            let _ = stack.pop();
            code.push(0x41);
            push_sleb128(code, i64::from(*key_is_heap));
            code.push(0x10);
            push_uleb128(code, ctx.rt.map_get as u64);
            code.push(0x23);
            push_uleb128(code, wasm32_rt::GLOBAL_ERR_SLOT as u64);
            code.push(0x21);
            push_uleb128(code, *err_slot as u64);
            code.push(0x42);
            push_sleb128(code, 0);
            code.push(0x24);
            push_uleb128(code, wasm32_rt::GLOBAL_ERR_SLOT as u64);
            if matches!(val_kind, ValKind::Float) {
                code.push(0xBF); // f64.reinterpret_i64
                stack.push(WTy::F64);
            } else {
                stack.push(match val_kind {
                    ValKind::Bool => WTy::Bool,
                    ValKind::Heap => WTy::Heap,
                    _ => WTy::Int,
                });
            }
        }
        Instr::MapHas { key_is_heap } => {
            let _ = stack.pop();
            let _ = stack.pop();
            code.push(0x41);
            push_sleb128(code, i64::from(*key_is_heap));
            code.push(0x10);
            push_uleb128(code, ctx.rt.map_has as u64);
            stack.push(WTy::Bool);
        }
        Instr::MapRemove { key_is_heap, .. } => {
            let _ = stack.pop();
            let _ = stack.pop();
            code.push(0x41);
            push_sleb128(code, i64::from(*key_is_heap));
            code.push(0x10);
            push_uleb128(code, ctx.rt.map_remove as u64);
            stack.push(WTy::Bool);
        }
        Instr::MapLen => {
            let _ = stack.pop();
            code.push(0xA7);
            code.push(0x29); // i64.load offset=0 (count)
            code.push(0x03);
            push_uleb128(code, 0);
            stack.push(WTy::Int);
        }
        Instr::Fail => {
            let _ = stack.pop();
            code.push(0x24);
            push_uleb128(code, wasm32_rt::GLOBAL_ERR_SLOT as u64);
            emit_dummy_ret(code, &ctx.func.ret);
            code.push(0x0F);
            stack.clear();
        }
        Instr::IsErr(err_slot) => {
            code.push(0x20);
            push_uleb128(code, *err_slot as u64);
            code.push(0x42);
            push_sleb128(code, 0);
            code.push(0x52);
            code.push(0xAD);
            stack.push(WTy::Bool);
        }
        Instr::TakeErr(err_slot) => {
            code.push(0x20);
            push_uleb128(code, *err_slot as u64);
            code.push(0x42);
            push_sleb128(code, 0);
            code.push(0x21);
            push_uleb128(code, *err_slot as u64);
            stack.push(WTy::Str);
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
            code.push(0x24);
            push_uleb128(code, wasm32_rt::GLOBAL_ERR_SLOT as u64);
            code.push(0x42);
            push_sleb128(code, 0);
            code.push(0x21);
            push_uleb128(code, *err_slot as u64);
            emit_dummy_ret(code, &ctx.func.ret);
            code.push(0x0F);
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
            code.push(0x42);
            push_sleb128(code, 0);
            code.push(0x24);
            push_uleb128(code, wasm32_rt::GLOBAL_ERR_SLOT as u64);
            code.push(0x10);
            push_uleb128(code, *fidx as u64);
            code.push(0x23);
            push_uleb128(code, wasm32_rt::GLOBAL_ERR_SLOT as u64);
            code.push(0x21);
            push_uleb128(code, *err_slot as u64);
            code.push(0x42);
            push_sleb128(code, 0);
            code.push(0x24);
            push_uleb128(code, wasm32_rt::GLOBAL_ERR_SLOT as u64);
            if let Some((_, Some(ret))) = ctx.func_sigs.get(callee) {
                stack.push(*ret);
            }
        }
        Instr::Neg => {
            let ty = stack.pop().unwrap_or(WTy::Int);
            if ty == WTy::F64 {
                code.push(0x9A);
                stack.push(WTy::F64);
            } else {
                code.push(0x42);
                push_sleb128(code, -1);
                code.push(0x7E);
                stack.push(WTy::Int);
            }
        }
        Instr::Not => {
            let _ = stack.pop();
            code.push(0x50);
            code.push(0xAD);
            stack.push(WTy::Bool);
        }
        Instr::IntToFloat => {
            let _ = stack.pop();
            code.push(0xB9);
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
            let rhs = stack.pop().unwrap_or(WTy::Int);
            let lhs = stack.pop().unwrap_or(WTy::Int);
            let is_float = lhs == WTy::F64 || rhs == WTy::F64;
            match (op, is_float) {
                (BinOp::Add, false) => {
                    code.push(0x7C);
                    stack.push(WTy::Int);
                }
                (BinOp::Sub, false) => {
                    code.push(0x7D);
                    stack.push(WTy::Int);
                }
                (BinOp::Mul, false) => {
                    code.push(0x7E);
                    stack.push(WTy::Int);
                }
                (BinOp::Div, false) => {
                    code.push(0x7F);
                    stack.push(WTy::Int);
                }
                (BinOp::Rem, false) => {
                    code.push(0x81);
                    stack.push(WTy::Int);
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
                    stack.push(WTy::Bool);
                }
                (BinOp::Ne, false) => {
                    code.push(0x52);
                    code.push(0xAD);
                    stack.push(WTy::Bool);
                }
                (BinOp::Lt, false) => {
                    code.push(0x53);
                    code.push(0xAD);
                    stack.push(WTy::Bool);
                }
                (BinOp::Gt, false) => {
                    code.push(0x55);
                    code.push(0xAD);
                    stack.push(WTy::Bool);
                }
                (BinOp::Le, false) => {
                    code.push(0x57);
                    code.push(0xAD);
                    stack.push(WTy::Bool);
                }
                (BinOp::Ge, false) => {
                    code.push(0x59);
                    code.push(0xAD);
                    stack.push(WTy::Bool);
                }
                (BinOp::Eq, true) => {
                    code.push(0x61);
                    code.push(0xAD);
                    stack.push(WTy::Bool);
                }
                (BinOp::Ne, true) => {
                    code.push(0x62);
                    code.push(0xAD);
                    stack.push(WTy::Bool);
                }
                (BinOp::Lt, true) => {
                    code.push(0x63);
                    code.push(0xAD);
                    stack.push(WTy::Bool);
                }
                (BinOp::Gt, true) => {
                    code.push(0x64);
                    code.push(0xAD);
                    stack.push(WTy::Bool);
                }
                (BinOp::Le, true) => {
                    code.push(0x65);
                    code.push(0xAD);
                    stack.push(WTy::Bool);
                }
                (BinOp::Ge, true) => {
                    code.push(0x66);
                    code.push(0xAD);
                    stack.push(WTy::Bool);
                }
                (BinOp::And, _) => {
                    code.push(0x83);
                    stack.push(WTy::Bool);
                }
                (BinOp::Or, _) => {
                    code.push(0x84);
                    stack.push(WTy::Bool);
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
        } if callee == "say" && *nargs == 1 => {
            if ctx.enable_wasi {
                let arg_ty = stack.pop().unwrap_or(WTy::Int);
                let say_fn = match arg_ty {
                    WTy::Str => ctx.rt.wasi_say_str,
                    WTy::Int => ctx.rt.wasi_say_int,
                    WTy::Bool => ctx.rt.wasi_say_bool,
                    WTy::F64 => ctx.rt.wasi_say_float,
                    WTy::Heap => {
                        return Err(format!(
                            "line {line}: 'say' on '--target wasi' supports string, int, float, and bool (not aggregate heap values)."
                        ));
                    }
                };
                if let Some(fidx) = say_fn {
                    code.push(0x10);
                    push_uleb128(code, fidx as u64);
                    return Ok(());
                }
            }
            return Err(format!(
                "line {line}: 'say' requires WASI stdout. Hint: Use `--target wasi` or return values from `--target wasm32`."
            ));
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
            code.push(0x0F);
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

fn encode_function_body(
    func: &FunctionInstr,
    func_indices: &HashMap<String, u32>,
    func_sigs: &HashMap<String, (Vec<WTy>, Option<WTy>)>,
    str_offsets: &[u32],
    rt: &RtFns,
    enable_wasi: bool,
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
        let w = wasm_valtype(ty)
            .ok_or_else(|| format!("function '{}': void local not supported", func.name))?;
        local_decls.push((1, w));
    }
    let tmp_i64_idx = func.local_types.len() as u32;
    local_decls.push((1, VAL_I64));
    let tmp_idx_idx = tmp_i64_idx + 1;
    local_decls.push((1, VAL_I64));
    let tmp_val_idx = tmp_idx_idx + 1;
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
        rt,
        tmp_i64_idx,
        tmp_idx_idx,
        tmp_val_idx,
        tmp_ptr_idx,
        enable_wasi,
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

    body.push(0x03);
    body.push(BLOCK_EMPTY);
    body.push(0x02);
    body.push(BLOCK_EMPTY);
    for _ in 0..nblocks {
        body.push(0x02);
        body.push(BLOCK_EMPTY);
    }
    body.push(0x20);
    push_uleb128(&mut body, pc_local_idx as u64);
    body.push(0x0E);
    push_uleb128(&mut body, nblocks as u64);
    for bi in 0..nblocks {
        push_uleb128(&mut body, bi as u64);
    }
    push_uleb128(&mut body, nblocks as u64);

    for (bi, &start) in leader_list.iter().enumerate() {
        body.push(0x0B);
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
                    body.push(0x50);
                    body.push(0x04);
                    body.push(BLOCK_EMPTY);
                    body.push(0x41);
                    push_sleb128(
                        &mut body,
                        block_of.get(target).copied().unwrap_or(nblocks) as i64,
                    );
                    body.push(0x21);
                    push_uleb128(&mut body, pc_local_idx as u64);
                    body.push(0x05);
                    body.push(0x41);
                    push_sleb128(
                        &mut body,
                        if bi + 1 < nblocks { bi + 1 } else { nblocks } as i64,
                    );
                    body.push(0x21);
                    push_uleb128(&mut body, pc_local_idx as u64);
                    body.push(0x0B);
                    body.push(0x0C);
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

    body.push(0x0B);
    body.push(0x0B);
    emit_dummy_ret(&mut body, &func.ret);
    body.push(0x0B);
    Ok(body)
}

/// Emit a standalone WebAssembly 1.0 MVP module (`.wasm`) with zero imports.
pub fn generate_wasm32(program: &Program) -> Result<Vec<u8>, String> {
    generate_wasm_inner(program, false)
}

/// Emit a WASI Preview 1 WebAssembly module importing `wasi_snapshot_preview1::fd_write`.
pub fn generate_wasi(program: &Program) -> Result<Vec<u8>, String> {
    generate_wasm_inner(program, true)
}

fn push_ftype(out: &mut Vec<u8>, params: &[u8], results: &[u8]) {
    out.push(0x60);
    push_uleb128(out, params.len() as u64);
    out.extend_from_slice(params);
    push_uleb128(out, results.len() as u64);
    out.extend_from_slice(results);
}

fn generate_wasm_inner(program: &Program, enable_wasi: bool) -> Result<Vec<u8>, String> {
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

    // Reserve 0..64 for null guard / WASI iovec scratch buffer.
    let mut data_bytes = Vec::new();
    let mut str_offsets = Vec::with_capacity(program.string_table.len());
    let mut cursor: u32 = wasm32_rt::WASI_RESERVED_BYTES;
    for s in &program.string_table {
        str_offsets.push(cursor);
        let len = s.len() as u32;
        data_bytes.extend_from_slice(&len.to_le_bytes());
        data_bytes.extend_from_slice(s.as_bytes());
        cursor += 4 + len;
    }
    let initial_heap = (cursor + 7) & !7;

    // Function index space:
    //   [imported fd_write if enable_wasi]
    //   [user functions]
    //   [__krell_alloc, __krell_str_concat, __krell_str_eq, __krell_hash_key,
    //    __krell_map_new, __krell_map_set, __krell_map_find, __krell_map_get,
    //    __krell_map_has, __krell_map_remove, (__krell_wasi_say_str if enable_wasi)]
    let import_count: u32 = u32::from(enable_wasi);
    let user_base = import_count;
    let rt_base = user_base + program.functions.len() as u32;
    let fn_alloc = rt_base;
    let fn_concat = rt_base + 1;
    let fn_str_eq = rt_base + 2;
    let fn_hash = rt_base + 3;
    let fn_map_new = rt_base + 4;
    let fn_map_set = rt_base + 5;
    let fn_map_find = rt_base + 6;
    let fn_map_get = rt_base + 7;
    let fn_map_has = rt_base + 8;
    let fn_map_remove = rt_base + 9;
    let fn_wasi_say_str = if enable_wasi {
        Some(rt_base + 10)
    } else {
        None
    };
    let fn_wasi_say_int = if enable_wasi {
        Some(rt_base + 11)
    } else {
        None
    };
    let fn_wasi_say_bool = if enable_wasi {
        Some(rt_base + 12)
    } else {
        None
    };
    let fn_wasi_say_float = if enable_wasi {
        Some(rt_base + 13)
    } else {
        None
    };
    let rt_count: u32 = 10 + if enable_wasi { 4 } else { 0 };

    let rt = RtFns {
        alloc: fn_alloc,
        concat: fn_concat,
        map_new: fn_map_new,
        map_set: fn_map_set,
        map_get: fn_map_get,
        map_has: fn_map_has,
        map_remove: fn_map_remove,
        wasi_say_str: fn_wasi_say_str,
        wasi_say_int: fn_wasi_say_int,
        wasi_say_bool: fn_wasi_say_bool,
        wasi_say_float: fn_wasi_say_float,
    };

    let mut func_indices: HashMap<String, u32> = HashMap::new();
    let mut func_sigs: HashMap<String, (Vec<WTy>, Option<WTy>)> = HashMap::new();
    for (idx, f) in program.functions.iter().enumerate() {
        func_indices.insert(f.name.clone(), user_base + idx as u32);
        let params: Vec<WTy> = f.param_types.iter().map(valtype_wty).collect();
        let ret = if matches!(f.ret, ValType::Void) {
            None
        } else {
            Some(valtype_wty(&f.ret))
        };
        func_sigs.insert(f.name.clone(), (params, ret));
    }

    // Section 1: Type section.
    let mut type_sec = Vec::new();
    let total_types = import_count + program.functions.len() as u32 + rt_count;
    push_uleb128(&mut type_sec, total_types as u64);
    if enable_wasi {
        // type 0: fd_write(i32, i32, i32, i32) -> i32
        push_ftype(
            &mut type_sec,
            &[VAL_I32, VAL_I32, VAL_I32, VAL_I32],
            &[VAL_I32],
        );
    }
    for f in &program.functions {
        let params: Vec<u8> = f
            .param_types
            .iter()
            .map(|pt| wasm_valtype(pt).unwrap_or(VAL_I64))
            .collect();
        let results: Vec<u8> = wasm_valtype(&f.ret).into_iter().collect();
        push_ftype(&mut type_sec, &params, &results);
    }
    push_ftype(&mut type_sec, &[VAL_I32], &[VAL_I32]); // alloc
    push_ftype(&mut type_sec, &[VAL_I64, VAL_I64], &[VAL_I64]); // concat
    push_ftype(&mut type_sec, &[VAL_I64, VAL_I64], &[VAL_I32]); // str_eq
    push_ftype(&mut type_sec, &[VAL_I64, VAL_I32], &[VAL_I64]); // hash
    push_ftype(&mut type_sec, &[VAL_I32], &[VAL_I64]); // map_new
    push_ftype(&mut type_sec, &[VAL_I64, VAL_I64, VAL_I64, VAL_I32], &[]); // map_set
    push_ftype(&mut type_sec, &[VAL_I64, VAL_I64, VAL_I32], &[VAL_I32]); // map_find
    push_ftype(&mut type_sec, &[VAL_I64, VAL_I64, VAL_I32], &[VAL_I64]); // map_get
    push_ftype(&mut type_sec, &[VAL_I64, VAL_I64, VAL_I32], &[VAL_I64]); // map_has
    push_ftype(&mut type_sec, &[VAL_I64, VAL_I64, VAL_I32], &[VAL_I64]); // map_remove
    if enable_wasi {
        push_ftype(&mut type_sec, &[VAL_I64], &[]); // wasi_say_str
        push_ftype(&mut type_sec, &[VAL_I64], &[]); // wasi_say_int
        push_ftype(&mut type_sec, &[VAL_I64], &[]); // wasi_say_bool
        push_ftype(&mut type_sec, &[VAL_F64], &[]); // wasi_say_float
    }

    // Section 2: Import section (WASI only).
    let mut import_sec = Vec::new();
    if enable_wasi {
        push_uleb128(&mut import_sec, 1);
        push_name(&mut import_sec, "wasi_snapshot_preview1");
        push_name(&mut import_sec, "fd_write");
        import_sec.push(0x00);
        push_uleb128(&mut import_sec, 0); // type 0
    }

    // Section 3: Function section.
    let defined_funcs = program.functions.len() as u32 + rt_count;
    let mut func_sec = Vec::new();
    push_uleb128(&mut func_sec, defined_funcs as u64);
    for idx in 0..defined_funcs {
        push_uleb128(&mut func_sec, (import_count + idx) as u64);
    }

    // Section 5: Memory section (1..=1024 pages).
    let mut mem_sec = Vec::new();
    push_uleb128(&mut mem_sec, 1);
    mem_sec.push(0x01);
    push_uleb128(&mut mem_sec, 1);
    push_uleb128(&mut mem_sec, wasm32_rt::MAX_WASM_PAGES as u64);

    // Section 6: Globals ($heap_ptr, $err_slot).
    let mut global_sec = Vec::new();
    push_uleb128(&mut global_sec, 2);
    global_sec.push(VAL_I32);
    global_sec.push(0x01);
    global_sec.push(0x41);
    push_sleb128(&mut global_sec, initial_heap as i64);
    global_sec.push(0x0B);
    global_sec.push(VAL_I64);
    global_sec.push(0x01);
    global_sec.push(0x42);
    push_sleb128(&mut global_sec, 0);
    global_sec.push(0x0B);

    // Section 7: Export section.
    let mut export_sec = Vec::new();
    push_uleb128(&mut export_sec, (program.functions.len() + 2) as u64);
    for (idx, f) in program.functions.iter().enumerate() {
        let exp_name = if enable_wasi && f.name == "main" {
            "_start"
        } else {
            f.name.as_str()
        };
        push_name(&mut export_sec, exp_name);
        export_sec.push(0x00);
        push_uleb128(&mut export_sec, (user_base + idx as u32) as u64);
    }
    push_name(&mut export_sec, "memory");
    export_sec.push(0x02);
    push_uleb128(&mut export_sec, 0);
    push_name(&mut export_sec, "__krell_alloc");
    export_sec.push(0x00);
    push_uleb128(&mut export_sec, fn_alloc as u64);

    // Section 10: Code section.
    let mut code_sec = Vec::new();
    push_uleb128(&mut code_sec, defined_funcs as u64);
    for f in &program.functions {
        let body =
            encode_function_body(f, &func_indices, &func_sigs, &str_offsets, &rt, enable_wasi)?;
        push_uleb128(&mut code_sec, body.len() as u64);
        code_sec.extend_from_slice(&body);
    }
    let rt_bodies = vec![
        wasm32_rt::encode_bump_alloc_body(),
        wasm32_rt::encode_str_concat_body(fn_alloc),
        wasm32_rt::encode_str_eq_body(),
        wasm32_rt::encode_hash_key_body(),
        wasm32_rt::encode_map_new_body(fn_alloc),
        wasm32_rt::encode_map_set_body(fn_alloc, fn_hash, fn_str_eq),
        wasm32_rt::encode_map_find_body(fn_hash, fn_str_eq),
        wasm32_rt::encode_map_get_body(fn_map_find),
        wasm32_rt::encode_map_has_body(fn_map_find),
        wasm32_rt::encode_map_remove_body(fn_map_find),
    ];
    for body in rt_bodies {
        push_uleb128(&mut code_sec, body.len() as u64);
        code_sec.extend_from_slice(&body);
    }
    if enable_wasi {
        for body in [
            wasm32_rt::encode_wasi_say_str_body(0),
            wasm32_rt::encode_wasi_say_int_body(0),
            wasm32_rt::encode_wasi_say_bool_body(0),
            wasm32_rt::encode_wasi_say_float_body(0),
        ] {
            push_uleb128(&mut code_sec, body.len() as u64);
            code_sec.extend_from_slice(&body);
        }
    }

    // Section 11: Data section (starting at WASI_RESERVED_BYTES = 64).
    let mut data_sec = Vec::new();
    if !data_bytes.is_empty() {
        push_uleb128(&mut data_sec, 1);
        data_sec.push(0x00);
        data_sec.push(0x41);
        push_sleb128(&mut data_sec, wasm32_rt::WASI_RESERVED_BYTES as i64);
        data_sec.push(0x0B);
        push_uleb128(&mut data_sec, data_bytes.len() as u64);
        data_sec.extend_from_slice(&data_bytes);
    }

    let mut out = Vec::new();
    out.extend_from_slice(&WASM_MAGIC);
    push_section(&mut out, 1, &type_sec);
    if enable_wasi {
        push_section(&mut out, 2, &import_sec);
    }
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
    fn emits_standalone_wasm32_and_wasi_modules() {
        let prog = Program {
            source_file: "hello.krl".to_string(),
            string_table: vec!["hello wasi".to_string()],
            structs: Vec::new(),
            has_limits: false,
            extern_funs: Vec::new(),
            functions: vec![mk_fn(
                "main",
                vec![],
                ValType::Void,
                vec![
                    Instr::PushStr(0),
                    Instr::Call {
                        func: "say".to_string(),
                        nargs: 1,
                    },
                    Instr::ReturnVoid,
                ],
            )],
        };
        let wasi = generate_wasi(&prog).expect("wasi emit");
        assert_eq!(&wasi[..8], &WASM_MAGIC);
        let lossy = String::from_utf8_lossy(&wasi);
        assert!(lossy.contains("wasi_snapshot_preview1"));
        assert!(lossy.contains("fd_write"));
        assert!(lossy.contains("_start"));

        let standalone_err = generate_wasm32(&prog).unwrap_err();
        assert!(standalone_err.contains("--target wasi"), "{standalone_err}");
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
