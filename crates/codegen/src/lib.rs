//! Krell code generator.
//!
//! Lowers Krell IR to a native Windows COFF object (x86_64) using Cranelift.
//! Int/float/bool are native Cranelift values. Strings, structs, and arrays
//! are runtime handles (reference-counted in the runtime).
//!
//! Milestone 2 adds:
//! - struct metadata registration at startup in `krell_entry`
//! - struct/array instructions with retain-on-read and release-old-on-write
//! - checked integer `/` and `%` (zero and `i64::MIN / -1` / `% -1`)
//! - checked float `/` (zero)
//! - embedded source filename + per-instruction line numbers for runtime errors

use cranelift_codegen::ir::{
    condcodes::{FloatCC, IntCC},
    types, AbiParam, InstBuilder, MachMemFlags, StackSlotData, StackSlotKind, UserFuncName,
};
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use ir::{Instr, Program, ValKind, ValType};
use parser::BinOp;
pub mod wasm32;
pub mod wasm32_rt;
pub use wasm32::{generate_wasi, generate_wasm32};

use std::collections::HashMap;

struct RtFuncs {
    new_string: FuncId,
    retain: FuncId,
    release: FuncId,
    concat: FuncId,
    str_eq: FuncId,
    register_struct: FuncId,
    register_struct_field: FuncId,
    struct_new: FuncId,
    struct_init_field: FuncId,
    struct_get: FuncId,
    struct_set: FuncId,
    array_new: FuncId,
    array_push_init: FuncId,
    array_push: FuncId,
    array_len: FuncId,
    array_pop: FuncId,
    array_remove_at: FuncId,
    array_get: FuncId,
    array_set: FuncId,
    int_to_str: FuncId,
    float_to_str: FuncId,
    bool_to_str: FuncId,
    str_len: FuncId,
    str_trim: FuncId,
    str_to_upper: FuncId,
    str_to_lower: FuncId,
    str_contains: FuncId,
    str_starts_with: FuncId,
    str_ends_with: FuncId,
    str_substr: FuncId,
    str_replace: FuncId,
    str_split: FuncId,
    str_parse_int: FuncId,
    str_parse_float: FuncId,
    math_abs_int: FuncId,
    math_abs_float: FuncId,
    math_min_int: FuncId,
    math_min_float: FuncId,
    math_max_int: FuncId,
    math_max_float: FuncId,
    math_floor: FuncId,
    math_ceil: FuncId,
    math_round: FuncId,
    math_sqrt: FuncId,
    math_pow: FuncId,
    int_to_float: FuncId,
    float_to_int: FuncId,
    file_exists: FuncId,
    read_file: FuncId,
    write_file: FuncId,
    append_file: FuncId,
    input_line: FuncId,
    json_object: FuncId,
    collect_cycles: FuncId,
    gc_stats: FuncId,
    sha256: FuncId,
    hmac_sha256: FuncId,
    base64_encode: FuncId,
    base64_decode: FuncId,
    format_time_iso: FuncId,
    rt_spawn: FuncId,
    rt_join: FuncId,
    rt_join_timeout: FuncId,
    rt_scope: FuncId,
    rt_race: FuncId,
    rt_mock_fs: FuncId,
    rt_mock_http: FuncId,
    rt_mock_reset: FuncId,
    rt_prop_seed: FuncId,
    rt_prop_int: FuncId,
    rt_prop_float: FuncId,
    rt_prop_bool: FuncId,
    rt_prop_string: FuncId,
    rt_prop_int_array: FuncId,
    rt_prop_check_int: FuncId,
    rt_cstr_new: FuncId,
    rt_cstr_free: FuncId,
    rt_cstr_to_string: FuncId,
    rt_args: FuncId,
    rt_time_ms: FuncId,
    rt_sleep: FuncId,
    rt_env: FuncId,
    rt_list_dir: FuncId,
    rt_make_dir: FuncId,
    rt_delete_file: FuncId,
    rt_http_get: FuncId,
    rt_http_post: FuncId,
    rt_http_stream_open: FuncId,
    rt_http_stream_next: FuncId,
    rt_http_stream_close: FuncId,
    rt_http_last_status: FuncId,
    rt_http_request_headers: FuncId,
    rt_http_serve: FuncId,
    rt_tcp_listen: FuncId,
    rt_tcp_accept: FuncId,
    rt_tcp_read: FuncId,
    rt_tcp_write: FuncId,
    rt_tcp_close: FuncId,
    rt_csv_parse: FuncId,
    rt_regex_match: FuncId,
    rt_regex_replace: FuncId,
    json_array: FuncId,
    json_from_str: FuncId,
    json_from_int: FuncId,
    json_from_float: FuncId,
    json_from_bool: FuncId,
    json_stringify: FuncId,
    json_parse: FuncId,
    json_get: FuncId,
    json_at: FuncId,
    json_as_string: FuncId,
    json_as_int: FuncId,
    json_as_float: FuncId,
    json_as_bool: FuncId,
    json_set: FuncId,
    json_push: FuncId,
    run_entry: FuncId,
    call_enter_named: FuncId,
    call_exit: FuncId,
    limit_push: FuncId,
    limit_pop: FuncId,
    step_check: FuncId,
    perm_push: FuncId,
    perm_pop: FuncId,
    map_new: FuncId,
    map_set_init: FuncId,
    map_set: FuncId,
    map_get: FuncId,
    map_has: FuncId,
    map_remove: FuncId,
    map_len: FuncId,
    map_keys: FuncId,
    panic_div_zero: FuncId,
    panic_overflow: FuncId,
    panic_error: FuncId,
    say_int: FuncId,
    say_float: FuncId,
    say_bool: FuncId,
    say_string: FuncId,
    say_heap: FuncId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    Int,
    Float,
    Bool,
    Str,
    Heap,
    Void,
}

impl Ty {
    fn is_heap(self) -> bool {
        matches!(self, Ty::Str | Ty::Heap)
    }
}

fn map_ty(t: &ValType) -> Ty {
    match t {
        ValType::Int | ValType::Ptr => Ty::Int,
        ValType::Float => Ty::Float,
        ValType::Bool => Ty::Bool,
        ValType::Str => Ty::Str,
        ValType::Struct(_) | ValType::Array(_) | ValType::Map(_, _) | ValType::Json => Ty::Heap,
        ValType::Void => Ty::Void,
    }
}

fn val_kind_code(k: ValKind) -> i64 {
    match k {
        ValKind::Int => 0,
        ValKind::Float => 1,
        ValKind::Bool => 2,
        ValKind::Heap => 3,
    }
}

fn ty_from_val_kind(k: ValKind) -> Ty {
    match k {
        ValKind::Int => Ty::Int,
        ValKind::Float => Ty::Float,
        ValKind::Bool => Ty::Bool,
        ValKind::Heap => Ty::Heap,
    }
}

fn cl_ty(t: Ty) -> types::Type {
    match t {
        Ty::Float => types::F64,
        _ => types::I64,
    }
}

struct StructMetaData {
    name_id: DataId,
    name_len: i64,
    fields: Vec<(DataId, i64, i64)>, // (field_name_id, field_name_len, kind_code)
}

fn host_call_conv() -> CallConv {
    if cfg!(windows) {
        CallConv::WindowsFastcall
    } else if cfg!(all(target_os = "macos", target_arch = "aarch64")) {
        CallConv::AppleAarch64
    } else {
        CallConv::SystemV
    }
}

fn emit_data_symbol(
    module: &mut ObjectModule,
    name: &str,
    bytes: &[u8],
) -> Result<(DataId, i64), String> {
    let data_id = module
        .declare_data(name, Linkage::Local, false, false)
        .map_err(|e| format!("declare data '{name}': {e}"))?;
    let mut desc = DataDescription::new();
    desc.define(bytes.to_vec().into_boxed_slice());
    module
        .define_data(data_id, &desc)
        .map_err(|e| format!("define data '{name}': {e}"))?;
    Ok((data_id, bytes.len() as i64))
}

pub fn generate(program: &Program) -> Result<Vec<u8>, String> {
    generate_with_opt(program, false)
}

/// Generate a native object file with optional Cranelift speed optimizations (`--release` / `-O`).
pub fn generate_with_opt(program: &Program, opt_speed: bool) -> Result<Vec<u8>, String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("is_pic", if cfg!(windows) { "false" } else { "true" })
        .map_err(|e| format!("settings error: {e}"))?;
    if opt_speed {
        flag_builder
            .set("opt_level", "speed")
            .map_err(|e| format!("settings error: {e}"))?;
        flag_builder
            .set("enable_alias_analysis", "true")
            .map_err(|e| format!("settings error: {e}"))?;
    }
    let isa_builder = cranelift_codegen::isa::lookup(target_lexicon::Triple::host())
        .map_err(|e| format!("ISA lookup error: {e}"))?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| format!("ISA error: {e}"))?;
    let frontend_config = isa.frontend_config();
    let mut module = ObjectModule::new(
        ObjectBuilder::new(
            isa,
            "krell".to_string(),
            cranelift_module::default_libcall_names(),
        )
        .map_err(|e| format!("object builder error: {e}"))?,
    );

    let rt = declare_runtime(&mut module)?;

    // Embed source filename for friendly runtime error messages.
    let (src_file_id, src_file_len) = emit_data_symbol(
        &mut module,
        "__krell_src_file",
        program.source_file.as_bytes(),
    )?;

    // Embed string literals.
    let mut string_data_ids: Vec<DataId> = Vec::new();
    let mut string_lens: Vec<i64> = Vec::new();
    for (i, s) in program.string_table.iter().enumerate() {
        let name = format!("__kstr_{}", i);
        let (data_id, len) = emit_data_symbol(&mut module, &name, s.as_bytes())?;
        string_data_ids.push(data_id);
        string_lens.push(len);
    }

    // Embed struct metadata names.
    let mut struct_meta_data: Vec<StructMetaData> = Vec::new();
    for (sid, layout) in program.structs.iter().enumerate() {
        let (name_id, name_len) = emit_data_symbol(
            &mut module,
            &format!("__kstruct_{}_name", sid),
            layout.name.as_bytes(),
        )?;
        let mut fields = Vec::with_capacity(layout.field_names.len());
        for (fid, fname) in layout.field_names.iter().enumerate() {
            let (fname_id, fname_len) = emit_data_symbol(
                &mut module,
                &format!("__kstruct_{}_f{}_name", sid, fid),
                fname.as_bytes(),
            )?;
            let kind = layout
                .field_types
                .get(fid)
                .map(|t| val_kind_code(t.val_kind()))
                .unwrap_or(0);
            fields.push((fname_id, fname_len, kind));
        }
        struct_meta_data.push(StructMetaData {
            name_id,
            name_len,
            fields,
        });
    }

    // Declare all Krell functions.
    let ptr_type = module.target_config().pointer_type();
    let mut func_ids: HashMap<String, FuncId> = HashMap::new();
    let mut func_sigs: HashMap<String, (Vec<Ty>, Ty, bool)> = HashMap::new();
    for ef in &program.extern_funs {
        let mut sig = module.make_signature();
        sig.call_conv = host_call_conv();
        for p in &ef.params {
            let ct = match p {
                ir::ValType::Float => types::F64,
                ir::ValType::Str | ir::ValType::Ptr => ptr_type,
                _ => types::I64,
            };
            sig.params.push(AbiParam::new(ct));
        }
        match ef.ret {
            ir::ValType::Void => {}
            ir::ValType::Float => sig.returns.push(AbiParam::new(types::F64)),
            ir::ValType::Str | ir::ValType::Ptr => sig.returns.push(AbiParam::new(ptr_type)),
            _ => sig.returns.push(AbiParam::new(types::I64)),
        }
        let fid = module
            .declare_function(&ef.name, Linkage::Import, &sig)
            .map_err(|e| format!("declare extern '{}' failed: {e}", ef.name))?;
        func_ids.insert(ef.name.clone(), fid);
    }
    for f in &program.functions {
        let mut sig = module.make_signature();
        sig.call_conv = host_call_conv();
        let params: Vec<Ty> = f.param_types.iter().map(map_ty).collect();
        let ret = map_ty(&f.ret);
        for p in &params {
            sig.params.push(AbiParam::new(cl_ty(*p)));
        }
        if f.is_fallible {
            sig.params.push(AbiParam::new(ptr_type));
        }
        if ret != Ty::Void {
            sig.returns.push(AbiParam::new(cl_ty(ret)));
        }
        let id = module
            .declare_function(&f.name, Linkage::Local, &sig)
            .map_err(|e| format!("declare function '{}': {e}", f.name))?;
        func_ids.insert(f.name.clone(), id);
        func_sigs.insert(f.name.clone(), (params, ret, f.is_fallible));
    }

    let mut entry_sig = module.make_signature();
    entry_sig.call_conv = host_call_conv();
    let entry_id = module
        .declare_function("krell_entry", Linkage::Export, &entry_sig)
        .map_err(|e| format!("declare entry: {e}"))?;

    for f in &program.functions {
        let fid = *func_ids
            .get(&f.name)
            .ok_or_else(|| format!("missing func id for {}", f.name))?;
        let (params, ret, _is_fallible) = func_sigs
            .get(&f.name)
            .cloned()
            .ok_or_else(|| format!("missing signature for {}", f.name))?;
        define_function(
            &mut module,
            &rt,
            &func_ids,
            &func_sigs,
            &string_data_ids,
            &string_lens,
            src_file_id,
            src_file_len,
            f,
            fid,
            &params,
            ret,
            frontend_config,
        )?;
    }

    define_entry(
        &mut module,
        &rt,
        &struct_meta_data,
        &func_ids,
        &func_sigs,
        entry_id,
        frontend_config,
    )?;

    // Standalone PE entry point (used when linked with lld-link without a C runtime).
    define_crt_entry(&mut module, &rt, entry_id, frontend_config)?;

    let product = module.finish();
    product.emit().map_err(|e| format!("emit: {e}"))
}

fn declare_runtime(module: &mut ObjectModule) -> Result<RtFuncs, String> {
    let ptr = module.target_config().pointer_type();
    let i64t = types::I64;
    let mk = |module: &mut ObjectModule,
              name: &str,
              params: &[types::Type],
              ret: Option<types::Type>|
     -> Result<FuncId, String> {
        let mut sig = module.make_signature();
        sig.call_conv = host_call_conv();
        for &p in params {
            sig.params.push(AbiParam::new(p));
        }
        if let Some(r) = ret {
            sig.returns.push(AbiParam::new(r));
        }
        module
            .declare_function(name, Linkage::Import, &sig)
            .map_err(|e| format!("declare {name}: {e}"))
    };
    Ok(RtFuncs {
        new_string: mk(module, "krell_rt_new_string", &[ptr, i64t], Some(i64t))?,
        retain: mk(module, "krell_rt_retain", &[i64t], None)?,
        release: mk(module, "krell_rt_release", &[i64t], None)?,
        concat: mk(module, "krell_rt_concat", &[i64t, i64t], Some(i64t))?,
        str_eq: mk(module, "krell_rt_str_eq", &[i64t, i64t], Some(i64t))?,
        register_struct: mk(
            module,
            "krell_rt_register_struct",
            &[i64t, ptr, i64t, i64t],
            None,
        )?,
        register_struct_field: mk(
            module,
            "krell_rt_register_struct_field",
            &[i64t, i64t, ptr, i64t, i64t],
            None,
        )?,
        struct_new: mk(module, "krell_rt_struct_new", &[i64t, i64t], Some(i64t))?,
        struct_init_field: mk(
            module,
            "krell_rt_struct_init_field",
            &[i64t, i64t, i64t],
            None,
        )?,
        struct_get: mk(
            module,
            "krell_rt_struct_get",
            &[i64t, i64t, i64t],
            Some(i64t),
        )?,
        struct_set: mk(
            module,
            "krell_rt_struct_set",
            &[i64t, i64t, i64t, i64t],
            None,
        )?,
        array_new: mk(module, "krell_rt_array_new", &[i64t], Some(i64t))?,
        array_push_init: mk(module, "krell_rt_array_push_init", &[i64t, i64t], None)?,
        array_push: mk(module, "krell_rt_array_push", &[i64t, i64t], None)?,
        array_len: mk(module, "krell_rt_array_len", &[i64t], Some(i64t))?,
        array_pop: mk(
            module,
            "krell_rt_array_pop",
            &[i64t, ptr, i64t, i64t],
            Some(i64t),
        )?,
        array_remove_at: mk(
            module,
            "krell_rt_array_remove_at",
            &[i64t, i64t, ptr, i64t, i64t],
            Some(i64t),
        )?,
        int_to_str: mk(module, "krell_rt_int_to_str", &[i64t], Some(i64t))?,
        float_to_str: mk(module, "krell_rt_float_to_str", &[types::F64], Some(i64t))?,
        bool_to_str: mk(module, "krell_rt_bool_to_str", &[i64t], Some(i64t))?,
        str_len: mk(module, "krell_rt_str_len", &[i64t], Some(i64t))?,
        str_trim: mk(module, "krell_rt_str_trim", &[i64t], Some(i64t))?,
        str_to_upper: mk(module, "krell_rt_str_to_upper", &[i64t], Some(i64t))?,
        str_to_lower: mk(module, "krell_rt_str_to_lower", &[i64t], Some(i64t))?,
        str_contains: mk(module, "krell_rt_str_contains", &[i64t, i64t], Some(i64t))?,
        str_starts_with: mk(
            module,
            "krell_rt_str_starts_with",
            &[i64t, i64t],
            Some(i64t),
        )?,
        str_ends_with: mk(module, "krell_rt_str_ends_with", &[i64t, i64t], Some(i64t))?,
        str_substr: mk(
            module,
            "krell_rt_str_substr",
            &[i64t, i64t, i64t, ptr, i64t, i64t],
            Some(i64t),
        )?,
        str_replace: mk(
            module,
            "krell_rt_str_replace",
            &[i64t, i64t, i64t],
            Some(i64t),
        )?,
        str_split: mk(module, "krell_rt_str_split", &[i64t, i64t, ptr], Some(i64t))?,
        str_parse_int: mk(module, "krell_rt_str_parse_int", &[i64t, ptr], Some(i64t))?,
        str_parse_float: mk(
            module,
            "krell_rt_str_parse_float",
            &[i64t, ptr],
            Some(types::F64),
        )?,
        math_abs_int: mk(module, "krell_rt_math_abs_int", &[i64t], Some(i64t))?,
        math_abs_float: mk(
            module,
            "krell_rt_math_abs_float",
            &[types::F64],
            Some(types::F64),
        )?,
        math_min_int: mk(module, "krell_rt_math_min_int", &[i64t, i64t], Some(i64t))?,
        math_min_float: mk(
            module,
            "krell_rt_math_min_float",
            &[types::F64, types::F64],
            Some(types::F64),
        )?,
        math_max_int: mk(module, "krell_rt_math_max_int", &[i64t, i64t], Some(i64t))?,
        math_max_float: mk(
            module,
            "krell_rt_math_max_float",
            &[types::F64, types::F64],
            Some(types::F64),
        )?,
        math_floor: mk(
            module,
            "krell_rt_math_floor",
            &[types::F64],
            Some(types::F64),
        )?,
        math_ceil: mk(
            module,
            "krell_rt_math_ceil",
            &[types::F64],
            Some(types::F64),
        )?,
        math_round: mk(
            module,
            "krell_rt_math_round",
            &[types::F64],
            Some(types::F64),
        )?,
        math_sqrt: mk(
            module,
            "krell_rt_math_sqrt",
            &[types::F64],
            Some(types::F64),
        )?,
        math_pow: mk(
            module,
            "krell_rt_math_pow",
            &[types::F64, types::F64],
            Some(types::F64),
        )?,
        int_to_float: mk(module, "krell_rt_int_to_float", &[i64t], Some(types::F64))?,
        float_to_int: mk(
            module,
            "krell_rt_float_to_int",
            &[types::F64, ptr],
            Some(i64t),
        )?,
        file_exists: mk(module, "krell_rt_file_exists", &[i64t], Some(i64t))?,
        read_file: mk(module, "krell_rt_read_file", &[i64t, ptr], Some(i64t))?,
        write_file: mk(module, "krell_rt_write_file", &[i64t, i64t, ptr], None)?,
        append_file: mk(module, "krell_rt_append_file", &[i64t, i64t, ptr], None)?,
        input_line: mk(module, "krell_rt_input_line", &[i64t, ptr], Some(i64t))?,
        json_object: mk(module, "krell_rt_json_object", &[], Some(i64t))?,
        collect_cycles: mk(module, "krell_rt_collect_cycles", &[], Some(i64t))?,
        gc_stats: mk(module, "krell_rt_gc_stats", &[], Some(i64t))?,
        sha256: mk(module, "krell_rt_sha256", &[i64t], Some(i64t))?,
        hmac_sha256: mk(module, "krell_rt_hmac_sha256", &[i64t, i64t], Some(i64t))?,
        base64_encode: mk(module, "krell_rt_base64_encode", &[i64t], Some(i64t))?,
        base64_decode: mk(module, "krell_rt_base64_decode", &[i64t, ptr], Some(i64t))?,
        format_time_iso: mk(module, "krell_rt_format_time_iso", &[i64t], Some(i64t))?,
        rt_spawn: mk(module, "krell_rt_spawn", &[ptr], Some(i64t))?,
        rt_join: mk(module, "krell_rt_join", &[i64t], None)?,
        rt_join_timeout: mk(
            module,
            "krell_rt_join_timeout",
            &[i64t, i64t, ptr],
            Some(i64t),
        )?,
        rt_scope: mk(module, "krell_rt_scope", &[ptr], None)?,
        rt_race: mk(module, "krell_rt_race", &[ptr, ptr], Some(i64t))?,
        rt_mock_fs: mk(module, "krell_rt_mock_fs", &[i64t, i64t], None)?,
        rt_mock_http: mk(module, "krell_rt_mock_http", &[i64t, i64t], None)?,
        rt_mock_reset: mk(module, "krell_rt_mock_reset", &[], None)?,
        rt_prop_seed: mk(module, "krell_rt_prop_seed", &[i64t], None)?,
        rt_prop_int: mk(module, "krell_rt_prop_int", &[i64t, i64t], Some(i64t))?,
        rt_prop_float: mk(
            module,
            "krell_rt_prop_float",
            &[types::F64, types::F64],
            Some(types::F64),
        )?,
        rt_prop_bool: mk(module, "krell_rt_prop_bool", &[], Some(i64t))?,
        rt_prop_string: mk(module, "krell_rt_prop_string", &[i64t], Some(i64t))?,
        rt_prop_int_array: mk(
            module,
            "krell_rt_prop_int_array",
            &[i64t, i64t, i64t],
            Some(i64t),
        )?,
        rt_prop_check_int: mk(
            module,
            "krell_rt_prop_check_int",
            &[i64t, i64t, i64t, i64t, ptr],
            Some(i64t),
        )?,
        rt_cstr_new: mk(module, "krell_rt_cstr_new", &[i64t], Some(i64t))?,
        rt_cstr_free: mk(module, "krell_rt_cstr_free", &[i64t], None)?,
        rt_cstr_to_string: mk(module, "krell_rt_cstr_to_string", &[i64t], Some(i64t))?,
        rt_args: mk(module, "krell_rt_args", &[], Some(i64t))?,
        rt_time_ms: mk(module, "krell_rt_time_ms", &[], Some(i64t))?,
        rt_sleep: mk(module, "krell_rt_sleep", &[i64t], None)?,
        rt_env: mk(module, "krell_rt_env", &[i64t, ptr], Some(i64t))?,
        rt_list_dir: mk(module, "krell_rt_list_dir", &[i64t, ptr], Some(i64t))?,
        rt_make_dir: mk(module, "krell_rt_make_dir", &[i64t, ptr], None)?,
        rt_delete_file: mk(module, "krell_rt_delete_file", &[i64t, ptr], None)?,
        rt_http_get: mk(module, "krell_rt_http_get", &[i64t, ptr], Some(i64t))?,
        rt_http_post: mk(module, "krell_rt_http_post", &[i64t, i64t, ptr], Some(i64t))?,
        rt_http_stream_open: mk(
            module,
            "krell_rt_http_stream_open",
            &[i64t, i64t, i64t, ptr],
            Some(i64t),
        )?,
        rt_http_stream_next: mk(
            module,
            "krell_rt_http_stream_next",
            &[i64t, ptr],
            Some(i64t),
        )?,
        rt_http_stream_close: mk(module, "krell_rt_http_stream_close", &[i64t], None)?,
        rt_http_last_status: mk(module, "krell_rt_http_last_status", &[], Some(i64t))?,
        rt_http_request_headers: mk(
            module,
            "krell_rt_http_request_headers",
            &[i64t, i64t, i64t, i64t, ptr],
            Some(i64t),
        )?,
        rt_http_serve: mk(
            module,
            "krell_rt_http_serve",
            &[i64t, i64t, i64t, ptr],
            None,
        )?,
        rt_tcp_listen: mk(module, "krell_rt_tcp_listen", &[i64t, ptr], Some(i64t))?,
        rt_tcp_accept: mk(module, "krell_rt_tcp_accept", &[i64t, ptr], Some(i64t))?,
        rt_tcp_read: mk(module, "krell_rt_tcp_read", &[i64t, ptr], Some(i64t))?,
        rt_tcp_write: mk(module, "krell_rt_tcp_write", &[i64t, i64t, ptr], None)?,
        rt_tcp_close: mk(module, "krell_rt_tcp_close", &[i64t], None)?,
        rt_csv_parse: mk(module, "krell_rt_csv_parse", &[i64t], Some(i64t))?,
        rt_regex_match: mk(module, "krell_rt_regex_match", &[i64t, i64t], Some(i64t))?,
        rt_regex_replace: mk(
            module,
            "krell_rt_regex_replace",
            &[i64t, i64t, i64t],
            Some(i64t),
        )?,
        json_array: mk(module, "krell_rt_json_array", &[], Some(i64t))?,
        json_from_str: mk(module, "krell_rt_json_from_str", &[i64t], Some(i64t))?,
        json_from_int: mk(module, "krell_rt_json_from_int", &[i64t], Some(i64t))?,
        json_from_float: mk(
            module,
            "krell_rt_json_from_float",
            &[types::F64],
            Some(i64t),
        )?,
        json_from_bool: mk(module, "krell_rt_json_from_bool", &[i64t], Some(i64t))?,
        json_stringify: mk(module, "krell_rt_json_stringify", &[i64t], Some(i64t))?,
        json_parse: mk(module, "krell_rt_json_parse", &[i64t, ptr], Some(i64t))?,
        json_get: mk(module, "krell_rt_json_get", &[i64t, i64t, ptr], Some(i64t))?,
        json_at: mk(module, "krell_rt_json_at", &[i64t, i64t, ptr], Some(i64t))?,
        json_as_string: mk(module, "krell_rt_json_as_string", &[i64t, ptr], Some(i64t))?,
        json_as_int: mk(module, "krell_rt_json_as_int", &[i64t, ptr], Some(i64t))?,
        json_as_float: mk(
            module,
            "krell_rt_json_as_float",
            &[i64t, ptr],
            Some(types::F64),
        )?,
        json_as_bool: mk(module, "krell_rt_json_as_bool", &[i64t, ptr], Some(i64t))?,
        json_set: mk(module, "krell_rt_json_set", &[i64t, i64t, i64t, ptr], None)?,
        json_push: mk(module, "krell_rt_json_push", &[i64t, i64t, ptr], None)?,
        run_entry: mk(module, "krell_rt_run_entry", &[ptr], None)?,
        call_enter_named: mk(
            module,
            "krell_rt_call_enter_named",
            &[ptr, i64t, ptr, i64t, i64t],
            None,
        )?,
        call_exit: mk(module, "krell_rt_call_exit", &[], None)?,
        limit_push: mk(
            module,
            "krell_rt_limit_push",
            &[ptr, i64t, i64t, i64t, i64t, i64t],
            None,
        )?,
        limit_pop: mk(module, "krell_rt_limit_pop", &[], None)?,
        step_check: mk(module, "krell_rt_step_check", &[ptr, i64t, i64t], None)?,
        perm_push: mk(
            module,
            "krell_rt_perm_push",
            &[ptr, i64t, i64t, ptr, i64t, i64t, ptr, i64t, i64t],
            None,
        )?,
        perm_pop: mk(module, "krell_rt_perm_pop", &[], None)?,
        array_get: mk(
            module,
            "krell_rt_array_get",
            &[i64t, i64t, i64t, ptr, i64t, i64t],
            Some(i64t),
        )?,
        array_set: mk(
            module,
            "krell_rt_array_set",
            &[i64t, i64t, i64t, i64t, ptr, i64t, i64t],
            None,
        )?,
        map_new: mk(module, "krell_rt_map_new", &[i64t, i64t], Some(i64t))?,
        map_set_init: mk(
            module,
            "krell_rt_map_set_init",
            &[i64t, i64t, i64t, i64t, i64t],
            None,
        )?,
        map_set: mk(
            module,
            "krell_rt_map_set",
            &[i64t, i64t, i64t, i64t, i64t],
            None,
        )?,
        map_get: mk(
            module,
            "krell_rt_map_get",
            &[i64t, i64t, i64t, i64t, ptr],
            Some(i64t),
        )?,
        map_has: mk(module, "krell_rt_map_has", &[i64t, i64t, i64t], Some(i64t))?,
        map_remove: mk(
            module,
            "krell_rt_map_remove",
            &[i64t, i64t, i64t, i64t],
            Some(i64t),
        )?,
        map_len: mk(module, "krell_rt_map_len", &[i64t], Some(i64t))?,
        map_keys: mk(module, "krell_rt_map_keys", &[i64t], Some(i64t))?,
        panic_div_zero: mk(module, "krell_rt_panic_div_zero", &[ptr, i64t, i64t], None)?,
        panic_overflow: mk(module, "krell_rt_panic_overflow", &[ptr, i64t, i64t], None)?,
        panic_error: mk(module, "krell_rt_panic_error", &[i64t], None)?,
        say_int: mk(module, "krell_rt_say_int", &[i64t], None)?,
        say_float: mk(module, "krell_rt_say_float", &[types::F64], None)?,
        say_bool: mk(module, "krell_rt_say_bool", &[i64t], None)?,
        say_string: mk(module, "krell_rt_say_string", &[i64t], None)?,
        say_heap: mk(module, "krell_rt_say_heap", &[i64t], None)?,
    })
}

fn define_entry(
    module: &mut ObjectModule,
    rt: &RtFuncs,
    struct_meta_data: &[StructMetaData],
    func_ids: &HashMap<String, FuncId>,
    func_sigs: &HashMap<String, (Vec<Ty>, Ty, bool)>,
    entry_id: FuncId,
    frontend_config: cranelift_codegen::isa::TargetFrontendConfig,
) -> Result<(), String> {
    let mut ctx = module.make_context();
    ctx.func.signature.call_conv = host_call_conv();
    let ptr_type = module.target_config().pointer_type();
    let mut fb_ctx = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
    let block = builder.create_block();
    builder.switch_to_block(block);

    // Register struct metadata before calling main().
    for (sid, meta) in struct_meta_data.iter().enumerate() {
        let name_local = module.declare_data_in_func(meta.name_id, builder.func);
        let name_ptr = builder.ins().symbol_value(ptr_type, name_local);
        let id_val = builder.ins().iconst(types::I64, sid as i64);
        let name_len = builder.ins().iconst(types::I64, meta.name_len);
        let nfields = builder.ins().iconst(types::I64, meta.fields.len() as i64);
        let reg = module.declare_func_in_func(rt.register_struct, builder.func);
        builder
            .ins()
            .call(reg, &[id_val, name_ptr, name_len, nfields]);

        for (fid, &(fname_id, fname_len, kind_code)) in meta.fields.iter().enumerate() {
            let f_local = module.declare_data_in_func(fname_id, builder.func);
            let f_ptr = builder.ins().symbol_value(ptr_type, f_local);
            let f_idx = builder.ins().iconst(types::I64, fid as i64);
            let f_len = builder.ins().iconst(types::I64, fname_len);
            let k_val = builder.ins().iconst(types::I64, kind_code);
            let reg_f = module.declare_func_in_func(rt.register_struct_field, builder.func);
            builder
                .ins()
                .call(reg_f, &[id_val, f_idx, f_ptr, f_len, k_val]);
        }
    }

    if let Some(&main_id) = func_ids.get("main") {
        let callee = module.declare_func_in_func(main_id, builder.func);
        let main_sig = func_sigs.get("main").cloned();
        let main_fallible = main_sig.as_ref().is_some_and(|(_, _, f)| *f);
        if main_fallible {
            let ss = builder.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                8,
                3,
            ));
            let zero = builder.ins().iconst(types::I64, 0);
            builder.ins().stack_store(ptr_type, zero, ss, 0);
            let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
            let inst = builder.ins().call(callee, &[err_ptr]);
            if let Some((_, ret, _)) = main_sig {
                if ret != Ty::Void {
                    let res = builder.inst_results(inst).to_vec();
                    if ret.is_heap() {
                        if let Some(&val) = res.first() {
                            let rel = module.declare_func_in_func(rt.release, builder.func);
                            builder.ins().call(rel, &[val]);
                        }
                    }
                }
            }
            let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
            let is_err = builder.ins().icmp(IntCC::NotEqual, err_val, zero);
            let err_blk = builder.create_block();
            let ok_blk = builder.create_block();
            builder.ins().brif(is_err, err_blk, &[], ok_blk, &[]);
            builder.switch_to_block(err_blk);
            let panic_fn = module.declare_func_in_func(rt.panic_error, builder.func);
            builder.ins().call(panic_fn, &[err_val]);
            builder
                .ins()
                .trap(cranelift_codegen::ir::TrapCode::unwrap_user(1));
            builder.switch_to_block(ok_blk);
        } else {
            let inst = builder.ins().call(callee, &[]);
            if let Some((_, ret, _)) = main_sig {
                if ret != Ty::Void {
                    let res = builder.inst_results(inst).to_vec();
                    if ret.is_heap() {
                        if let Some(&val) = res.first() {
                            let rel = module.declare_func_in_func(rt.release, builder.func);
                            builder.ins().call(rel, &[val]);
                        }
                    }
                }
            }
        }
    }
    builder.ins().return_(&[]);
    builder.seal_all_blocks();
    builder.finalize(frontend_config);
    module
        .define_function(entry_id, &mut ctx)
        .map_err(|e| format!("define entry: {e}"))?;
    module.clear_context(&mut ctx);
    Ok(())
}

fn define_crt_entry(
    module: &mut ObjectModule,
    rt: &RtFuncs,
    entry_id: FuncId,
    frontend_config: cranelift_codegen::isa::TargetFrontendConfig,
) -> Result<(), String> {
    let mut sig = module.make_signature();
    sig.call_conv = CallConv::WindowsFastcall;
    let crt_id = module
        .declare_function("krell_main_crt", Linkage::Export, &sig)
        .map_err(|e| format!("declare krell_main_crt: {e}"))?;

    let mut ctx = module.make_context();
    ctx.func.signature = sig;
    let mut fb_ctx = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
    let block = builder.create_block();
    builder.switch_to_block(block);
    builder.seal_block(block);

    let ptr_type = module.target_config().pointer_type();
    let entry_fn = module.declare_func_in_func(entry_id, builder.func);
    let entry_ptr = builder.ins().func_addr(ptr_type, entry_fn);
    let run_fn = module.declare_func_in_func(rt.run_entry, builder.func);
    builder.ins().call(run_fn, &[entry_ptr]);
    builder.ins().return_(&[]);
    builder.finalize(frontend_config);

    module
        .define_function(crt_id, &mut ctx)
        .map_err(|e| format!("define krell_main_crt: {e}"))?;
    module.clear_context(&mut ctx);
    Ok(())
}

fn to_raw_i64(
    builder: &mut FunctionBuilder,
    v: cranelift_codegen::ir::Value,
    ty: Ty,
) -> cranelift_codegen::ir::Value {
    if ty == Ty::Float {
        builder.ins().bitcast(types::I64, MachMemFlags::new(), v)
    } else {
        v
    }
}

fn from_raw_i64(
    builder: &mut FunctionBuilder,
    raw: cranelift_codegen::ir::Value,
    kind: ValKind,
) -> (cranelift_codegen::ir::Value, Ty) {
    let ty = ty_from_val_kind(kind);
    if ty == Ty::Float {
        let f = builder.ins().bitcast(types::F64, MachMemFlags::new(), raw);
        (f, Ty::Float)
    } else {
        (raw, ty)
    }
}

#[allow(clippy::too_many_arguments)]
fn emit_div_zero_trap(
    module: &mut ObjectModule,
    rt: &RtFuncs,
    builder: &mut FunctionBuilder,
    src_file_id: DataId,
    src_file_len: i64,
    line: i64,
    ptr_type: types::Type,
    is_overflow: bool,
) {
    let local = module.declare_data_in_func(src_file_id, builder.func);
    let fptr = builder.ins().symbol_value(ptr_type, local);
    let flen = builder.ins().iconst(types::I64, src_file_len);
    let lval = builder.ins().iconst(types::I64, line);
    let target_fn = if is_overflow {
        rt.panic_overflow
    } else {
        rt.panic_div_zero
    };
    let callee = module.declare_func_in_func(target_fn, builder.func);
    builder.ins().call(callee, &[fptr, flen, lval]);
    builder
        .ins()
        .trap(cranelift_codegen::ir::TrapCode::unwrap_user(1));
}

#[allow(clippy::too_many_arguments)]
fn define_function(
    module: &mut ObjectModule,
    rt: &RtFuncs,
    func_ids: &HashMap<String, FuncId>,
    func_sigs: &HashMap<String, (Vec<Ty>, Ty, bool)>,
    string_data_ids: &[DataId],
    string_lens: &[i64],
    src_file_id: DataId,
    src_file_len: i64,
    f: &ir::FunctionInstr,
    fid: FuncId,
    params: &[Ty],
    ret: Ty,
    frontend_config: cranelift_codegen::isa::TargetFrontendConfig,
) -> Result<(), String> {
    let mut ctx = module.make_context();
    ctx.func.signature.call_conv = host_call_conv();
    for p in params {
        ctx.func.signature.params.push(AbiParam::new(cl_ty(*p)));
    }
    if f.is_fallible {
        ctx.func
            .signature
            .params
            .push(AbiParam::new(module.target_config().pointer_type()));
    }
    if ret != Ty::Void {
        ctx.func.signature.returns.push(AbiParam::new(cl_ty(ret)));
    }
    ctx.func.name = UserFuncName::user(0, fid.as_u32());

    let mut fb_ctx = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
    let ptr_type = module.target_config().pointer_type();

    let n = f.instrs.len();
    let mut is_leader = vec![false; n];
    if n > 0 {
        is_leader[0] = true;
    }
    for (i, ins) in f.instrs.iter().enumerate() {
        match ins {
            Instr::Jump(t) | Instr::JumpIfFalse(t) => {
                if *t < n {
                    is_leader[*t] = true;
                }
                if i + 1 < n {
                    is_leader[i + 1] = true;
                }
            }
            Instr::Return | Instr::ReturnVoid if i + 1 < n => {
                is_leader[i + 1] = true;
            }
            _ => {}
        }
    }
    let mut blocks: HashMap<usize, cranelift_codegen::ir::Block> = HashMap::new();
    for (i, leader) in is_leader.iter().enumerate().take(n) {
        if *leader {
            blocks.insert(i, builder.create_block());
        }
    }

    // Declare locals.
    let mut vars: Vec<Variable> = Vec::new();
    let mut local_tys: Vec<Ty> = Vec::new();
    for i in 0..f.nlocals {
        let ty = f.local_types.get(i).map(map_ty).unwrap_or(Ty::Int);
        local_tys.push(ty);
        vars.push(builder.declare_var(cl_ty(ty)));
    }

    let entry = *blocks.get(&0).ok_or_else(|| "empty function".to_string())?;
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);
    // Init locals to default (0 for heap handles so release is safe).
    for i in 0..f.nlocals {
        let v = match local_tys[i] {
            Ty::Float => builder.ins().f64const(0.0),
            _ => builder.ins().iconst(types::I64, 0),
        };
        builder.def_var(vars[i], v);
    }
    // Bind params (caller passes owned handles).
    for (i, &slot) in f.params.iter().enumerate() {
        let val = builder.block_params(entry)[i];
        builder.def_var(vars[slot], val);
    }
    let err_out_param = if f.is_fallible {
        Some(builder.block_params(entry)[f.params.len()])
    } else {
        None
    };

    // Guard against unbounded recursion and record call frame for stack traces.
    {
        let mut dd = DataDescription::new();
        dd.define(f.name.as_bytes().to_vec().into_boxed_slice());
        let sym = format!("__krell_trace_fn_{}", f.name);
        let name_id = module
            .declare_data(&sym, Linkage::Local, false, false)
            .map_err(|e| format!("declare trace fn data {sym}: {e}"))?;
        module
            .define_data(name_id, &dd)
            .map_err(|e| format!("define trace fn data {sym}: {e}"))?;
        let fn_local = module.declare_data_in_func(name_id, builder.func);
        let nptr = builder.ins().symbol_value(ptr_type, fn_local);
        let nlen = builder.ins().iconst(types::I64, f.name.len() as i64);

        let first_line = f.lines.first().copied().unwrap_or(1) as i64;
        let local = module.declare_data_in_func(src_file_id, builder.func);
        let fptr = builder.ins().symbol_value(ptr_type, local);
        let flen = builder.ins().iconst(types::I64, src_file_len);
        let lval = builder.ins().iconst(types::I64, first_line);
        let enter_fn = module.declare_func_in_func(rt.call_enter_named, builder.func);
        builder
            .ins()
            .call(enter_fn, &[nptr, nlen, fptr, flen, lval]);
    }
    if let Some(lim) = f.limit {
        let mut dd = DataDescription::new();
        dd.define(f.name.as_bytes().to_vec().into_boxed_slice());
        let sym = format!("__krell_fn_name_{}", f.name);
        let name_id = module
            .declare_data(&sym, Linkage::Local, false, false)
            .map_err(|e| format!("declare fn name data {sym}: {e}"))?;
        module
            .define_data(name_id, &dd)
            .map_err(|e| format!("define fn name data {sym}: {e}"))?;
        let local = module.declare_data_in_func(name_id, builder.func);
        let nptr = builder.ins().symbol_value(ptr_type, local);
        let nlen = builder.ins().iconst(types::I64, f.name.len() as i64);
        let has_mem = builder
            .ins()
            .iconst(types::I64, i64::from(lim.max_memory.is_some()));
        let max_mem = builder
            .ins()
            .iconst(types::I64, lim.max_memory.unwrap_or(0) as i64);
        let has_steps = builder
            .ins()
            .iconst(types::I64, i64::from(lim.max_steps.is_some()));
        let max_steps = builder
            .ins()
            .iconst(types::I64, lim.max_steps.unwrap_or(0) as i64);
        let push_fn = module.declare_func_in_func(rt.limit_push, builder.func);
        builder.ins().call(
            push_fn,
            &[nptr, nlen, has_mem, max_mem, has_steps, max_steps],
        );
    }
    if let Some(allow) = &f.allow {
        let mut mk_str = |sym: &str,
                          text: &str,
                          b: &mut FunctionBuilder|
         -> Result<
            (cranelift_codegen::ir::Value, cranelift_codegen::ir::Value),
            String,
        > {
            let mut dd = DataDescription::new();
            dd.define(text.as_bytes().to_vec().into_boxed_slice());
            let did = module
                .declare_data(sym, Linkage::Local, false, false)
                .map_err(|e| format!("declare perm data {sym}: {e}"))?;
            module
                .define_data(did, &dd)
                .map_err(|e| format!("define perm data {sym}: {e}"))?;
            let local = module.declare_data_in_func(did, b.func);
            let p = b.ins().symbol_value(ptr_type, local);
            let l = b.ins().iconst(types::I64, text.len() as i64);
            Ok((p, l))
        };
        let (nptr, nlen) = mk_str(
            &format!("__krell_perm_fn_{}", f.name),
            &f.name,
            &mut builder,
        )?;
        let (rmode, rptr, rlen) = match &allow.fs_read {
            ir::FsPerm::Deny => (
                builder.ins().iconst(types::I64, 0),
                builder.ins().iconst(ptr_type, 0),
                builder.ins().iconst(types::I64, 0),
            ),
            ir::FsPerm::AllowAll => (
                builder.ins().iconst(types::I64, 1),
                builder.ins().iconst(ptr_type, 0),
                builder.ins().iconst(types::I64, 0),
            ),
            ir::FsPerm::Prefix(pre) => {
                let (p, l) = mk_str(&format!("__krell_perm_r_{}", f.name), pre, &mut builder)?;
                (builder.ins().iconst(types::I64, 2), p, l)
            }
        };
        let (wmode, wptr, wlen) = match &allow.fs_write {
            ir::FsPerm::Deny => (
                builder.ins().iconst(types::I64, 0),
                builder.ins().iconst(ptr_type, 0),
                builder.ins().iconst(types::I64, 0),
            ),
            ir::FsPerm::AllowAll => (
                builder.ins().iconst(types::I64, 1),
                builder.ins().iconst(ptr_type, 0),
                builder.ins().iconst(types::I64, 0),
            ),
            ir::FsPerm::Prefix(pre) => {
                let (p, l) = mk_str(&format!("__krell_perm_w_{}", f.name), pre, &mut builder)?;
                (builder.ins().iconst(types::I64, 2), p, l)
            }
        };
        let net_v = builder.ins().iconst(types::I64, i64::from(allow.net));
        let push_fn = module.declare_func_in_func(rt.perm_push, builder.func);
        builder.ins().call(
            push_fn,
            &[nptr, nlen, rmode, rptr, rlen, wmode, wptr, wlen, net_v],
        );
    }

    let mut stack: Vec<cranelift_codegen::ir::Value> = Vec::new();
    let mut tstack: Vec<Ty> = Vec::new();
    let mut block_stack_tys: HashMap<usize, Vec<Ty>> = HashMap::new();
    let mut terminated = false;

    let ensure_block_params = |target: usize,
                               cur_tys: &[Ty],
                               blocks: &HashMap<usize, cranelift_codegen::ir::Block>,
                               block_stack_tys: &mut HashMap<usize, Vec<Ty>>,
                               builder: &mut FunctionBuilder|
     -> Result<cranelift_codegen::ir::Block, String> {
        let dest = *blocks
            .get(&target)
            .ok_or_else(|| format!("bad jump target {target}"))?;
        if let Some(existing) = block_stack_tys.get(&target) {
            if existing.len() != cur_tys.len() {
                return Err(format!(
                    "stack depth mismatch jumping to {target}: expected {}, got {}",
                    existing.len(),
                    cur_tys.len()
                ));
            }
            return Ok(dest);
        }
        for ty in cur_tys {
            let ct = match ty {
                Ty::Float => types::F64,
                _ => types::I64,
            };
            builder.append_block_param(dest, ct);
        }
        block_stack_tys.insert(target, cur_tys.to_vec());
        Ok(dest)
    };

    let mut i: usize = 0;
    while i < n {
        if is_leader[i] && i != 0 {
            if !terminated && blocks.contains_key(&i) {
                let target =
                    ensure_block_params(i, &tstack, &blocks, &mut block_stack_tys, &mut builder)?;
                let args: Vec<cranelift_codegen::ir::BlockArg> = stack
                    .iter()
                    .map(|&v| cranelift_codegen::ir::BlockArg::Value(v))
                    .collect();
                builder.ins().jump(target, &args);
            }
            let b = *blocks
                .get(&i)
                .ok_or_else(|| format!("missing block for {i}"))?;
            builder.switch_to_block(b);
            stack = builder.block_params(b).to_vec();
            tstack = block_stack_tys.get(&i).cloned().unwrap_or_default();
            terminated = false;
        }
        if terminated {
            i += 1;
            continue;
        }

        let line = f.lines.get(i).copied().unwrap_or(1) as i64;

        match &f.instrs[i] {
            Instr::PushInt(v) => {
                stack.push(builder.ins().iconst(types::I64, *v));
                tstack.push(Ty::Int);
            }
            Instr::PushFloat(v) => {
                stack.push(builder.ins().f64const(*v));
                tstack.push(Ty::Float);
            }
            Instr::PushBool(v) => {
                stack.push(
                    builder
                        .ins()
                        .iconst(types::I64, if *v { 1i64 } else { 0i64 }),
                );
                tstack.push(Ty::Bool);
            }
            Instr::PushStr(idx) => {
                let data_id = *string_data_ids
                    .get(*idx)
                    .ok_or_else(|| format!("bad string index {idx}"))?;
                let local = module.declare_data_in_func(data_id, builder.func);
                let ptr_val = builder.ins().symbol_value(ptr_type, local);
                let len_val = builder
                    .ins()
                    .iconst(types::I64, *string_lens.get(*idx).unwrap_or(&0));
                let callee = module.declare_func_in_func(rt.new_string, builder.func);
                let call = builder.ins().call(callee, &[ptr_val, len_val]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::BinOp(op) => {
                let (rhs, rty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (lhs, lty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let is_float = lty == Ty::Float || rty == Ty::Float;
                if is_float {
                    if *op == BinOp::Rem {
                        return Err("operator '%' is only supported for integers".to_string());
                    }
                    if *op == BinOp::Div {
                        let zero_f = builder.ins().f64const(0.0);
                        let is_zero = builder.ins().fcmp(FloatCC::Equal, rhs, zero_f);
                        let trap_blk = builder.create_block();
                        let cont_blk = builder.create_block();
                        builder.ins().brif(is_zero, trap_blk, &[], cont_blk, &[]);
                        builder.switch_to_block(trap_blk);
                        emit_div_zero_trap(
                            module,
                            rt,
                            &mut builder,
                            src_file_id,
                            src_file_len,
                            line,
                            ptr_type,
                            false,
                        );
                        builder.switch_to_block(cont_blk);
                    }
                    let (res, out_ty) = emit_float_binop(&mut builder, *op, lhs, rhs);
                    stack.push(res);
                    tstack.push(out_ty);
                } else if lty.is_heap() && *op == BinOp::Eq {
                    let callee = module.declare_func_in_func(rt.str_eq, builder.func);
                    let call = builder.ins().call(callee, &[lhs, rhs]);
                    let res = builder.inst_results(call)[0];
                    let rel = module.declare_func_in_func(rt.release, builder.func);
                    builder.ins().call(rel, &[lhs]);
                    builder.ins().call(rel, &[rhs]);
                    stack.push(res);
                    tstack.push(Ty::Bool);
                } else if lty.is_heap() && *op == BinOp::Ne {
                    let callee = module.declare_func_in_func(rt.str_eq, builder.func);
                    let call = builder.ins().call(callee, &[lhs, rhs]);
                    let eq = builder.inst_results(call)[0];
                    let rel = module.declare_func_in_func(rt.release, builder.func);
                    builder.ins().call(rel, &[lhs]);
                    builder.ins().call(rel, &[rhs]);
                    let one = builder.ins().iconst(types::I64, 1);
                    stack.push(builder.ins().bxor(eq, one));
                    tstack.push(Ty::Bool);
                } else {
                    if matches!(op, BinOp::Div | BinOp::Rem) {
                        // Guard rhs == 0
                        let zero = builder.ins().iconst(types::I64, 0);
                        let is_zero = builder.ins().icmp(IntCC::Equal, rhs, zero);
                        let trap_zero = builder.create_block();
                        let check_ovf = builder.create_block();
                        let trap_ovf = builder.create_block();
                        let cont_blk = builder.create_block();
                        builder.ins().brif(is_zero, trap_zero, &[], check_ovf, &[]);

                        builder.switch_to_block(trap_zero);
                        emit_div_zero_trap(
                            module,
                            rt,
                            &mut builder,
                            src_file_id,
                            src_file_len,
                            line,
                            ptr_type,
                            false,
                        );

                        // Guard i64::MIN / -1 and i64::MIN % -1 (triggers #DE trap on x86_64)
                        builder.switch_to_block(check_ovf);
                        let min_val = builder.ins().iconst(types::I64, i64::MIN);
                        let neg_one = builder.ins().iconst(types::I64, -1);
                        let is_min = builder.ins().icmp(IntCC::Equal, lhs, min_val);
                        let is_neg1 = builder.ins().icmp(IntCC::Equal, rhs, neg_one);
                        let is_ovf = builder.ins().band(is_min, is_neg1);
                        builder.ins().brif(is_ovf, trap_ovf, &[], cont_blk, &[]);

                        builder.switch_to_block(trap_ovf);
                        emit_div_zero_trap(
                            module,
                            rt,
                            &mut builder,
                            src_file_id,
                            src_file_len,
                            line,
                            ptr_type,
                            true,
                        );

                        builder.switch_to_block(cont_blk);
                    }
                    if matches!(op, BinOp::Add | BinOp::Sub | BinOp::Mul) {
                        let (res, ovf) = match op {
                            BinOp::Add => builder.ins().sadd_overflow(lhs, rhs),
                            BinOp::Sub => builder.ins().ssub_overflow(lhs, rhs),
                            BinOp::Mul => builder.ins().smul_overflow(lhs, rhs),
                            _ => unreachable!(),
                        };
                        let trap_ovf = builder.create_block();
                        let cont_blk = builder.create_block();
                        builder.ins().brif(ovf, trap_ovf, &[], cont_blk, &[]);
                        builder.switch_to_block(trap_ovf);
                        emit_div_zero_trap(
                            module,
                            rt,
                            &mut builder,
                            src_file_id,
                            src_file_len,
                            line,
                            ptr_type,
                            true,
                        );
                        builder.switch_to_block(cont_blk);
                        stack.push(res);
                        tstack.push(Ty::Int);
                    } else {
                        let (res, out_ty) = emit_int_binop(&mut builder, *op, lhs, rhs);
                        stack.push(res);
                        tstack.push(out_ty);
                    }
                }
            }
            Instr::Concat => {
                let (rhs, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (lhs, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let callee = module.declare_func_in_func(rt.concat, builder.func);
                let call = builder.ins().call(callee, &[lhs, rhs]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::Neg => {
                let (v, ty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                if ty == Ty::Float {
                    stack.push(builder.ins().fneg(v));
                    tstack.push(Ty::Float);
                } else {
                    stack.push(builder.ins().ineg(v));
                    tstack.push(Ty::Int);
                }
            }
            Instr::Not => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let one = builder.ins().iconst(types::I64, 1);
                stack.push(builder.ins().bxor(v, one));
                tstack.push(Ty::Bool);
            }
            Instr::Call { func, nargs } => {
                let mut args: Vec<(cranelift_codegen::ir::Value, Ty)> = Vec::new();
                for _ in 0..*nargs {
                    args.push(pop_typed(&mut stack, &mut tstack, &mut builder));
                }
                args.reverse();
                if func == "say" {
                    let (arg, aty) = args
                        .first()
                        .copied()
                        .unwrap_or((builder.ins().iconst(types::I64, 0), Ty::Int));
                    emit_say(module, rt, &mut builder, arg, aty);
                } else if let Some(&callee_id) = func_ids.get(func) {
                    let callee_ref = module.declare_func_in_func(callee_id, builder.func);
                    let arg_vals: Vec<cranelift_codegen::ir::Value> =
                        args.iter().map(|(v, _)| *v).collect();
                    let inst = builder.ins().call(callee_ref, &arg_vals);
                    let sig = func_sigs.get(func).cloned();
                    let rty = sig.map(|(_, r, _)| r).unwrap_or(Ty::Void);
                    if rty != Ty::Void {
                        stack.push(builder.inst_results(inst)[0]);
                        tstack.push(rty);
                    }
                } else {
                    return Err(format!("unknown function in codegen: {func}"));
                }
            }
            Instr::CallFallible {
                func,
                nargs,
                err_slot,
            } => {
                let mut args: Vec<(cranelift_codegen::ir::Value, Ty)> = Vec::new();
                for _ in 0..*nargs {
                    args.push(pop_typed(&mut stack, &mut tstack, &mut builder));
                }
                args.reverse();
                let Some(&callee_id) = func_ids.get(func) else {
                    return Err(format!("unknown function in codegen: {func}"));
                };
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let callee_ref = module.declare_func_in_func(callee_id, builder.func);
                let mut arg_vals: Vec<cranelift_codegen::ir::Value> =
                    args.iter().map(|(v, _)| *v).collect();
                arg_vals.push(err_ptr);
                let inst = builder.ins().call(callee_ref, &arg_vals);
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                let sig = func_sigs.get(func).cloned();
                let rty = sig.map(|(_, r, _)| r).unwrap_or(Ty::Void);
                if rty != Ty::Void {
                    stack.push(builder.inst_results(inst)[0]);
                    tstack.push(rty);
                }
            }
            Instr::Fail => {
                let (err_handle, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                for (slot, ty) in local_tys.iter().enumerate().take(f.nlocals) {
                    if ty.is_heap() {
                        let val = builder.use_var(vars[slot]);
                        let callee = module.declare_func_in_func(rt.release, builder.func);
                        builder.ins().call(callee, &[val]);
                    }
                }
                if let Some(err_out) = err_out_param {
                    builder
                        .ins()
                        .store(MachMemFlags::new(), err_handle, err_out, 0);
                }
                if f.allow.is_some() {
                    let pop_fn = module.declare_func_in_func(rt.perm_pop, builder.func);
                    builder.ins().call(pop_fn, &[]);
                }
                if f.limit.is_some() {
                    let pop_fn = module.declare_func_in_func(rt.limit_pop, builder.func);
                    builder.ins().call(pop_fn, &[]);
                }
                let exit_fn = module.declare_func_in_func(rt.call_exit, builder.func);
                builder.ins().call(exit_fn, &[]);
                if ret == Ty::Void {
                    builder.ins().return_(&[]);
                } else {
                    let dummy = match ret {
                        Ty::Float => builder.ins().f64const(0.0),
                        _ => builder.ins().iconst(types::I64, 0),
                    };
                    builder.ins().return_(&[dummy]);
                }
                terminated = true;
            }
            Instr::IsErr(err_slot) => {
                let v = builder.use_var(vars[*err_slot]);
                let zero = builder.ins().iconst(types::I64, 0);
                let is_err = builder.ins().icmp(IntCC::NotEqual, v, zero);
                stack.push(b2i(&mut builder, is_err));
                tstack.push(Ty::Bool);
            }
            Instr::TakeErr(err_slot) => {
                let v = builder.use_var(vars[*err_slot]);
                let zero = builder.ins().iconst(types::I64, 0);
                builder.def_var(vars[*err_slot], zero);
                stack.push(v);
                tstack.push(Ty::Str);
            }
            Instr::DropErr(err_slot) => {
                let v = builder.use_var(vars[*err_slot]);
                let rel = module.declare_func_in_func(rt.release, builder.func);
                builder.ins().call(rel, &[v]);
                let zero = builder.ins().iconst(types::I64, 0);
                builder.def_var(vars[*err_slot], zero);
            }
            Instr::PropagateErr(err_slot) => {
                let err_handle = builder.use_var(vars[*err_slot]);
                let zero = builder.ins().iconst(types::I64, 0);
                builder.def_var(vars[*err_slot], zero);
                for (slot, ty) in local_tys.iter().enumerate().take(f.nlocals) {
                    if ty.is_heap() {
                        let val = builder.use_var(vars[slot]);
                        let callee = module.declare_func_in_func(rt.release, builder.func);
                        builder.ins().call(callee, &[val]);
                    }
                }
                if let Some(err_out) = err_out_param {
                    builder
                        .ins()
                        .store(MachMemFlags::new(), err_handle, err_out, 0);
                }
                if f.allow.is_some() {
                    let pop_fn = module.declare_func_in_func(rt.perm_pop, builder.func);
                    builder.ins().call(pop_fn, &[]);
                }
                if f.limit.is_some() {
                    let pop_fn = module.declare_func_in_func(rt.limit_pop, builder.func);
                    builder.ins().call(pop_fn, &[]);
                }
                let exit_fn = module.declare_func_in_func(rt.call_exit, builder.func);
                builder.ins().call(exit_fn, &[]);
                if ret == Ty::Void {
                    builder.ins().return_(&[]);
                } else {
                    let dummy = match ret {
                        Ty::Float => builder.ins().f64const(0.0),
                        _ => builder.ins().iconst(types::I64, 0),
                    };
                    builder.ins().return_(&[dummy]);
                }
                terminated = true;
            }
            Instr::Jump(target) => {
                let dest = ensure_block_params(
                    *target,
                    &tstack,
                    &blocks,
                    &mut block_stack_tys,
                    &mut builder,
                )?;
                let args: Vec<cranelift_codegen::ir::BlockArg> = stack
                    .iter()
                    .map(|&v| cranelift_codegen::ir::BlockArg::Value(v))
                    .collect();
                builder.ins().jump(dest, &args);
                terminated = true;
            }
            Instr::JumpIfFalse(target) => {
                let (cond, _cty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let zero = builder.ins().iconst(types::I64, 0);
                let is_false = builder.ins().icmp(IntCC::Equal, cond, zero);
                let dest = ensure_block_params(
                    *target,
                    &tstack,
                    &blocks,
                    &mut block_stack_tys,
                    &mut builder,
                )?;
                let fallthrough = ensure_block_params(
                    i + 1,
                    &tstack,
                    &blocks,
                    &mut block_stack_tys,
                    &mut builder,
                )?;
                let args: Vec<cranelift_codegen::ir::BlockArg> = stack
                    .iter()
                    .map(|&v| cranelift_codegen::ir::BlockArg::Value(v))
                    .collect();
                builder
                    .ins()
                    .brif(is_false, dest, &args, fallthrough, &args);
                terminated = true;
            }
            Instr::SetVar(slot) => {
                let (v, vty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let slot_ty = local_tys.get(*slot).copied().unwrap_or(vty);
                if slot_ty.is_heap() {
                    let old = builder.use_var(vars[*slot]);
                    let callee = module.declare_func_in_func(rt.release, builder.func);
                    builder.ins().call(callee, &[old]);
                }
                builder.def_var(vars[*slot], v);
            }
            Instr::GetVar(slot) => {
                let v = builder.use_var(vars[*slot]);
                let slot_ty = local_tys.get(*slot).copied().unwrap_or(Ty::Int);
                if slot_ty.is_heap() {
                    let callee = module.declare_func_in_func(rt.retain, builder.func);
                    builder.ins().call(callee, &[v]);
                }
                stack.push(v);
                tstack.push(slot_ty);
            }
            Instr::Pop => {
                let (v, vty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                if vty.is_heap() {
                    let callee = module.declare_func_in_func(rt.release, builder.func);
                    builder.ins().call(callee, &[v]);
                }
            }
            Instr::ReleaseVar(slot) => {
                let slot_ty = local_tys.get(*slot).copied().unwrap_or(Ty::Int);
                if slot_ty.is_heap() {
                    let val = builder.use_var(vars[*slot]);
                    let callee = module.declare_func_in_func(rt.release, builder.func);
                    builder.ins().call(callee, &[val]);
                    let zero = builder.ins().iconst(types::I64, 0);
                    builder.def_var(vars[*slot], zero);
                }
            }
            Instr::NewStruct { struct_id, nfields } => {
                let mut vals: Vec<(cranelift_codegen::ir::Value, Ty)> = Vec::new();
                for _ in 0..*nfields {
                    vals.push(pop_typed(&mut stack, &mut tstack, &mut builder));
                }
                vals.reverse();
                let sid_v = builder.ins().iconst(types::I64, *struct_id as i64);
                let nf_v = builder.ins().iconst(types::I64, *nfields as i64);
                let new_fn = module.declare_func_in_func(rt.struct_new, builder.func);
                let call = builder.ins().call(new_fn, &[sid_v, nf_v]);
                let handle = builder.inst_results(call)[0];
                let init_fn = module.declare_func_in_func(rt.struct_init_field, builder.func);
                for (offset, (val, ty)) in vals.into_iter().enumerate() {
                    let off_v = builder.ins().iconst(types::I64, offset as i64);
                    let raw = to_raw_i64(&mut builder, val, ty);
                    builder.ins().call(init_fn, &[handle, off_v, raw]);
                }
                stack.push(handle);
                tstack.push(Ty::Heap);
            }
            Instr::GetField { offset, kind } => {
                let (obj, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let off_v = builder.ins().iconst(types::I64, *offset as i64);
                let heap_v = builder
                    .ins()
                    .iconst(types::I64, if *kind == ValKind::Heap { 1 } else { 0 });
                let get_fn = module.declare_func_in_func(rt.struct_get, builder.func);
                let call = builder.ins().call(get_fn, &[obj, off_v, heap_v]);
                let raw = builder.inst_results(call)[0];
                let (val, ty) = from_raw_i64(&mut builder, raw, *kind);
                stack.push(val);
                tstack.push(ty);
            }
            Instr::SetField { offset, is_heap } => {
                let (val, vty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (obj, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let off_v = builder.ins().iconst(types::I64, *offset as i64);
                let raw = to_raw_i64(&mut builder, val, vty);
                let heap_v = builder
                    .ins()
                    .iconst(types::I64, if *is_heap { 1 } else { 0 });
                let set_fn = module.declare_func_in_func(rt.struct_set, builder.func);
                builder.ins().call(set_fn, &[obj, off_v, raw, heap_v]);
            }
            Instr::NewArray { len, elem_kind } => {
                let mut elems: Vec<(cranelift_codegen::ir::Value, Ty)> = Vec::new();
                for _ in 0..*len {
                    elems.push(pop_typed(&mut stack, &mut tstack, &mut builder));
                }
                elems.reverse();
                let kind_v = builder.ins().iconst(types::I64, val_kind_code(*elem_kind));
                let new_fn = module.declare_func_in_func(rt.array_new, builder.func);
                let call = builder.ins().call(new_fn, &[kind_v]);
                let handle = builder.inst_results(call)[0];
                let push_fn = module.declare_func_in_func(rt.array_push_init, builder.func);
                for (val, ty) in elems {
                    let raw = to_raw_i64(&mut builder, val, ty);
                    builder.ins().call(push_fn, &[handle, raw]);
                }
                stack.push(handle);
                tstack.push(Ty::Heap);
            }
            Instr::GetIndex { elem_kind } => {
                let (idx, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (arr, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let heap_v = builder
                    .ins()
                    .iconst(types::I64, if *elem_kind == ValKind::Heap { 1 } else { 0 });
                let local = module.declare_data_in_func(src_file_id, builder.func);
                let fptr = builder.ins().symbol_value(ptr_type, local);
                let flen = builder.ins().iconst(types::I64, src_file_len);
                let lval = builder.ins().iconst(types::I64, line);
                let get_fn = module.declare_func_in_func(rt.array_get, builder.func);
                let call = builder
                    .ins()
                    .call(get_fn, &[arr, idx, heap_v, fptr, flen, lval]);
                let raw = builder.inst_results(call)[0];
                let (val, ty) = from_raw_i64(&mut builder, raw, *elem_kind);
                stack.push(val);
                tstack.push(ty);
            }
            Instr::SetIndex { elem_is_heap } => {
                let (val, vty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (idx, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (arr, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let raw = to_raw_i64(&mut builder, val, vty);
                let heap_v = builder
                    .ins()
                    .iconst(types::I64, if *elem_is_heap { 1 } else { 0 });
                let local = module.declare_data_in_func(src_file_id, builder.func);
                let fptr = builder.ins().symbol_value(ptr_type, local);
                let flen = builder.ins().iconst(types::I64, src_file_len);
                let lval = builder.ins().iconst(types::I64, line);
                let set_fn = module.declare_func_in_func(rt.array_set, builder.func);
                builder
                    .ins()
                    .call(set_fn, &[arr, idx, raw, heap_v, fptr, flen, lval]);
            }
            Instr::ArrayLen => {
                let (arr, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let len_fn = module.declare_func_in_func(rt.array_len, builder.func);
                let call = builder.ins().call(len_fn, &[arr]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::ArrayPop { elem_kind } => {
                let (arr, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let local = module.declare_data_in_func(src_file_id, builder.func);
                let fptr = builder.ins().symbol_value(ptr_type, local);
                let flen = builder.ins().iconst(types::I64, src_file_len);
                let lval = builder.ins().iconst(types::I64, line);
                let pop_fn = module.declare_func_in_func(rt.array_pop, builder.func);
                let call = builder.ins().call(pop_fn, &[arr, fptr, flen, lval]);
                let raw = builder.inst_results(call)[0];
                let (val, ty) = from_raw_i64(&mut builder, raw, *elem_kind);
                stack.push(val);
                tstack.push(ty);
            }
            Instr::ArrayRemoveAt { elem_kind } => {
                let (idx, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (arr, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let local = module.declare_data_in_func(src_file_id, builder.func);
                let fptr = builder.ins().symbol_value(ptr_type, local);
                let flen = builder.ins().iconst(types::I64, src_file_len);
                let lval = builder.ins().iconst(types::I64, line);
                let rem_fn = module.declare_func_in_func(rt.array_remove_at, builder.func);
                let call = builder.ins().call(rem_fn, &[arr, idx, fptr, flen, lval]);
                let raw = builder.inst_results(call)[0];
                let (val, ty) = from_raw_i64(&mut builder, raw, *elem_kind);
                stack.push(val);
                tstack.push(ty);
            }
            Instr::IntToStr => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.int_to_str, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::FloatToStr => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.float_to_str, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::BoolToStr => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.bool_to_str, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::StrLen => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.str_len, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::StrTrim => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.str_trim, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::StrToUpper => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.str_to_upper, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::StrToLower => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.str_to_lower, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::StrContains => {
                let (sub, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.str_contains, builder.func);
                let call = builder.ins().call(f, &[h, sub]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Bool);
            }
            Instr::StrStartsWith => {
                let (p, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.str_starts_with, builder.func);
                let call = builder.ins().call(f, &[h, p]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Bool);
            }
            Instr::StrEndsWith => {
                let (sf, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.str_ends_with, builder.func);
                let call = builder.ins().call(f, &[h, sf]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Bool);
            }
            Instr::StrSubstr => {
                let (count, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (start, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let local = module.declare_data_in_func(src_file_id, builder.func);
                let fptr = builder.ins().symbol_value(ptr_type, local);
                let flen = builder.ins().iconst(types::I64, src_file_len);
                let lval = builder.ins().iconst(types::I64, line);
                let f = module.declare_func_in_func(rt.str_substr, builder.func);
                let call = builder.ins().call(f, &[h, start, count, fptr, flen, lval]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::StrReplace => {
                let (to, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (from, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.str_replace, builder.func);
                let call = builder.ins().call(f, &[h, from, to]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::StrSplit { err_slot } => {
                let (sep, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.str_split, builder.func);
                let call = builder.ins().call(f, &[h, sep, err_ptr]);
                let arr_h = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(arr_h);
                tstack.push(Ty::Heap);
            }
            Instr::StrParseInt { err_slot } => {
                let (h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.str_parse_int, builder.func);
                let call = builder.ins().call(f, &[h, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Int);
            }
            Instr::StrParseFloat { err_slot } => {
                let (h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.str_parse_float, builder.func);
                let call = builder.ins().call(f, &[h, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Float);
            }
            Instr::MathAbsInt => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.math_abs_int, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::MathAbsFloat => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.math_abs_float, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Float);
            }
            Instr::MathMinInt => {
                let (b, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (a, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.math_min_int, builder.func);
                let call = builder.ins().call(f, &[a, b]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::MathMinFloat => {
                let (b, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (a, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.math_min_float, builder.func);
                let call = builder.ins().call(f, &[a, b]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Float);
            }
            Instr::MathMaxInt => {
                let (b, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (a, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.math_max_int, builder.func);
                let call = builder.ins().call(f, &[a, b]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::MathMaxFloat => {
                let (b, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (a, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.math_max_float, builder.func);
                let call = builder.ins().call(f, &[a, b]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Float);
            }
            Instr::MathFloor => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.math_floor, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Float);
            }
            Instr::MathCeil => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.math_ceil, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Float);
            }
            Instr::MathRound => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.math_round, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Float);
            }
            Instr::MathSqrt => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.math_sqrt, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Float);
            }
            Instr::MathPow => {
                let (b, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (a, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.math_pow, builder.func);
                let call = builder.ins().call(f, &[a, b]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Float);
            }
            Instr::IntToFloat => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.int_to_float, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Float);
            }
            Instr::FloatToInt { err_slot } => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.float_to_int, builder.func);
                let call = builder.ins().call(f, &[v, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Int);
            }
            Instr::FileExists => {
                let (p, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.file_exists, builder.func);
                let call = builder.ins().call(f, &[p]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Bool);
            }
            Instr::ReadFile { err_slot } => {
                let (p, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.read_file, builder.func);
                let call = builder.ins().call(f, &[p, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Str);
            }
            Instr::WriteFile { err_slot } => {
                let (content, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (p, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.write_file, builder.func);
                builder.ins().call(f, &[p, content, err_ptr]);
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
            }
            Instr::AppendFile { err_slot } => {
                let (content, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (p, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.append_file, builder.func);
                builder.ins().call(f, &[p, content, err_ptr]);
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
            }
            Instr::InputLine { err_slot } => {
                let (prompt, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.input_line, builder.func);
                let call = builder.ins().call(f, &[prompt, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Str);
            }
            Instr::Spawn { func } => {
                let target_id = *func_ids
                    .get(func)
                    .ok_or_else(|| format!("unknown spawn target function '{func}'"))?;
                let target_fn = module.declare_func_in_func(target_id, builder.func);
                let fn_ptr = builder.ins().func_addr(ptr_type, target_fn);
                let sp = module.declare_func_in_func(rt.rt_spawn, builder.func);
                let call = builder.ins().call(sp, &[fn_ptr]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::Join => {
                let (tid, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let jn = module.declare_func_in_func(rt.rt_join, builder.func);
                builder.ins().call(jn, &[tid]);
            }
            Instr::JoinTimeout { err_slot } => {
                let (timeout_ms, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (tid, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_join_timeout, builder.func);
                let call = builder.ins().call(f, &[tid, timeout_ms, err_addr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Int);
            }
            Instr::Scope { func } => {
                let target_id = *func_ids
                    .get(func)
                    .ok_or_else(|| format!("unknown scope target function '{func}'"))?;
                let target_fn = module.declare_func_in_func(target_id, builder.func);
                let fn_ptr = builder.ins().func_addr(ptr_type, target_fn);
                let sc = module.declare_func_in_func(rt.rt_scope, builder.func);
                builder.ins().call(sc, &[fn_ptr]);
            }
            Instr::Race { a, b } => {
                let a_id = *func_ids
                    .get(a)
                    .ok_or_else(|| format!("unknown race target function '{a}'"))?;
                let b_id = *func_ids
                    .get(b)
                    .ok_or_else(|| format!("unknown race target function '{b}'"))?;
                let a_fn = module.declare_func_in_func(a_id, builder.func);
                let b_fn = module.declare_func_in_func(b_id, builder.func);
                let a_ptr = builder.ins().func_addr(ptr_type, a_fn);
                let b_ptr = builder.ins().func_addr(ptr_type, b_fn);
                let rc = module.declare_func_in_func(rt.rt_race, builder.func);
                let call = builder.ins().call(rc, &[a_ptr, b_ptr]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::CollectCycles => {
                let f = module.declare_func_in_func(rt.collect_cycles, builder.func);
                let call = builder.ins().call(f, &[]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::GcStats => {
                let f = module.declare_func_in_func(rt.gc_stats, builder.func);
                let call = builder.ins().call(f, &[]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::Sha256 => {
                let (sh, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.sha256, builder.func);
                let call = builder.ins().call(f, &[sh]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::HmacSha256 => {
                let (mh, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (kh, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.hmac_sha256, builder.func);
                let call = builder.ins().call(f, &[kh, mh]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::Base64Encode => {
                let (sh, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.base64_encode, builder.func);
                let call = builder.ins().call(f, &[sh]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::Base64Decode { err_slot } => {
                let (sh, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.base64_decode, builder.func);
                let call = builder.ins().call(f, &[sh, err_ptr]);
                let res = builder.inst_results(call)[0];
                let ev = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], ev);
                stack.push(res);
                tstack.push(Ty::Heap);
            }
            Instr::FormatTimeIso => {
                let (ms, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.format_time_iso, builder.func);
                let call = builder.ins().call(f, &[ms]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::MockFs => {
                let (content_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (path_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_mock_fs, builder.func);
                builder.ins().call(f, &[path_h, content_h]);
            }
            Instr::MockHttp => {
                let (resp_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (url_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_mock_http, builder.func);
                builder.ins().call(f, &[url_h, resp_h]);
            }
            Instr::MockReset => {
                let f = module.declare_func_in_func(rt.rt_mock_reset, builder.func);
                builder.ins().call(f, &[]);
            }
            Instr::PropSeed => {
                let (seed, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_prop_seed, builder.func);
                builder.ins().call(f, &[seed]);
            }
            Instr::PropInt => {
                let (hi, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (lo, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_prop_int, builder.func);
                let call = builder.ins().call(f, &[lo, hi]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::PropFloat => {
                let (hi, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (lo, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_prop_float, builder.func);
                let call = builder.ins().call(f, &[lo, hi]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Float);
            }
            Instr::PropBool => {
                let f = module.declare_func_in_func(rt.rt_prop_bool, builder.func);
                let call = builder.ins().call(f, &[]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::PropString => {
                let (max_len, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_prop_string, builder.func);
                let call = builder.ins().call(f, &[max_len]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::PropIntArray => {
                let (hi, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (lo, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (max_len, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_prop_int_array, builder.func);
                let call = builder.ins().call(f, &[max_len, lo, hi]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::PropCheckInt { pred } => {
                let (hi, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (lo, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (cases, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (name_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let target_id = *func_ids
                    .get(pred)
                    .ok_or_else(|| format!("unknown property predicate function '{pred}'"))?;
                let target_fn = module.declare_func_in_func(target_id, builder.func);
                let fn_ptr = builder.ins().func_addr(ptr_type, target_fn);
                let f = module.declare_func_in_func(rt.rt_prop_check_int, builder.func);
                let call = builder.ins().call(f, &[name_h, cases, lo, hi, fn_ptr]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::CallExtern {
                name,
                arg_types,
                ret_type,
            } => {
                let mut raw_args: Vec<cranelift_codegen::ir::Value> =
                    Vec::with_capacity(arg_types.len());
                for _ in 0..arg_types.len() {
                    let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                    raw_args.push(v);
                }
                raw_args.reverse();
                let mut call_args = Vec::with_capacity(arg_types.len());
                let mut temp_cstrs = Vec::new();
                for (val, aty) in raw_args.into_iter().zip(arg_types.iter()) {
                    if *aty == ir::ValType::Str {
                        let fnew = module.declare_func_in_func(rt.rt_cstr_new, builder.func);
                        let c = builder.ins().call(fnew, &[val]);
                        let ptr_val = builder.inst_results(c)[0];
                        temp_cstrs.push(ptr_val);
                        call_args.push(ptr_val);
                    } else {
                        call_args.push(val);
                    }
                }
                let fid = *func_ids
                    .get(name)
                    .ok_or_else(|| format!("unknown extern function '{name}'"))?;
                let callee = module.declare_func_in_func(fid, builder.func);
                let call = builder.ins().call(callee, &call_args);
                let res_opt = builder.inst_results(call).first().copied();
                for cptr in temp_cstrs {
                    let ffree = module.declare_func_in_func(rt.rt_cstr_free, builder.func);
                    builder.ins().call(ffree, &[cptr]);
                }
                match ret_type {
                    ir::ValType::Void => {}
                    ir::ValType::Float => {
                        let v = res_opt
                            .ok_or_else(|| format!("extern '{name}' did not return a float"))?;
                        stack.push(v);
                        tstack.push(Ty::Float);
                    }
                    ir::ValType::Str => {
                        let raw_ptr = res_opt
                            .ok_or_else(|| format!("extern '{name}' did not return a pointer"))?;
                        let fstr = module.declare_func_in_func(rt.rt_cstr_to_string, builder.func);
                        let c = builder.ins().call(fstr, &[raw_ptr]);
                        stack.push(builder.inst_results(c)[0]);
                        tstack.push(Ty::Str);
                    }
                    ir::ValType::Bool => {
                        let v = res_opt
                            .ok_or_else(|| format!("extern '{name}' did not return a bool"))?;
                        let zero = builder.ins().iconst(types::I64, 0);
                        let cmp = builder.ins().icmp(IntCC::NotEqual, v, zero);
                        let norm = builder.ins().uextend(types::I64, cmp);
                        stack.push(norm);
                        tstack.push(Ty::Int);
                    }
                    _ => {
                        let v = res_opt
                            .ok_or_else(|| format!("extern '{name}' did not return an int"))?;
                        stack.push(v);
                        tstack.push(Ty::Int);
                    }
                }
            }
            Instr::Args => {
                let f = module.declare_func_in_func(rt.rt_args, builder.func);
                let call = builder.ins().call(f, &[]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::TimeMs => {
                let f = module.declare_func_in_func(rt.rt_time_ms, builder.func);
                let call = builder.ins().call(f, &[]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::Sleep => {
                let (ms, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_sleep, builder.func);
                builder.ins().call(f, &[ms]);
            }
            Instr::Env { err_slot } => {
                let (name_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_env, builder.func);
                let call = builder.ins().call(f, &[name_h, err_addr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Str);
            }
            Instr::ListDir { err_slot } => {
                let (path_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_list_dir, builder.func);
                let call = builder.ins().call(f, &[path_h, err_addr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Heap);
            }
            Instr::MakeDir { err_slot } => {
                let (path_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_make_dir, builder.func);
                builder.ins().call(f, &[path_h, err_addr]);
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
            }
            Instr::DeleteFile { err_slot } => {
                let (path_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_delete_file, builder.func);
                builder.ins().call(f, &[path_h, err_addr]);
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
            }
            Instr::HttpServe { err_slot } => {
                let (max_req, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (body_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (addr_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_http_serve, builder.func);
                builder.ins().call(f, &[addr_h, body_h, max_req, err_addr]);
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
            }
            Instr::TcpListen { err_slot } => {
                let (addr_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_tcp_listen, builder.func);
                let call = builder.ins().call(f, &[addr_h, err_addr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Int);
            }
            Instr::TcpAccept { err_slot } => {
                let (lid, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_tcp_accept, builder.func);
                let call = builder.ins().call(f, &[lid, err_addr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Int);
            }
            Instr::TcpRead { err_slot } => {
                let (sid, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_tcp_read, builder.func);
                let call = builder.ins().call(f, &[sid, err_addr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Str);
            }
            Instr::TcpWrite { err_slot } => {
                let (data_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (sid, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_tcp_write, builder.func);
                builder.ins().call(f, &[sid, data_h, err_addr]);
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
            }
            Instr::TcpClose => {
                let (hid, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_tcp_close, builder.func);
                builder.ins().call(f, &[hid]);
            }
            Instr::CsvParse => {
                let (text_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_csv_parse, builder.func);
                let call = builder.ins().call(f, &[text_h]);
                let val = builder.inst_results(call)[0];
                stack.push(val);
                tstack.push(Ty::Heap);
            }
            Instr::RegexMatch => {
                let (text_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (pat_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_regex_match, builder.func);
                let call = builder.ins().call(f, &[pat_h, text_h]);
                let val = builder.inst_results(call)[0];
                stack.push(val);
                tstack.push(Ty::Bool);
            }
            Instr::RegexReplace => {
                let (repl_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (text_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (pat_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_regex_replace, builder.func);
                let call = builder.ins().call(f, &[pat_h, text_h, repl_h]);
                let val = builder.inst_results(call)[0];
                stack.push(val);
                tstack.push(Ty::Str);
            }
            Instr::HttpGet { err_slot } => {
                let (url_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_http_get, builder.func);
                let call = builder.ins().call(f, &[url_h, err_addr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Str);
            }
            Instr::HttpPost { err_slot } => {
                let (body_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (url_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_http_post, builder.func);
                let call = builder.ins().call(f, &[url_h, body_h, err_addr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Str);
            }
            Instr::HttpStreamOpen { err_slot } => {
                let (body_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (url_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (method_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_http_stream_open, builder.func);
                let call = builder.ins().call(f, &[method_h, url_h, body_h, err_addr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Int);
            }
            Instr::HttpStreamNext { err_slot } => {
                let (hid, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_http_stream_next, builder.func);
                let call = builder.ins().call(f, &[hid, err_addr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Str);
            }
            Instr::HttpStreamClose => {
                let (hid, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.rt_http_stream_close, builder.func);
                builder.ins().call(f, &[hid]);
            }
            Instr::HttpLastStatus => {
                let f = module.declare_func_in_func(rt.rt_http_last_status, builder.func);
                let call = builder.ins().call(f, &[]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::HttpRequestHeaders { err_slot } => {
                let (headers_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (body_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (url_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (method_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_addr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.rt_http_request_headers, builder.func);
                let call = builder
                    .ins()
                    .call(f, &[method_h, url_h, body_h, headers_h, err_addr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Str);
            }
            Instr::JsonObject => {
                let f = module.declare_func_in_func(rt.json_object, builder.func);
                let call = builder.ins().call(f, &[]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::JsonArray => {
                let f = module.declare_func_in_func(rt.json_array, builder.func);
                let call = builder.ins().call(f, &[]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::JsonFromStr => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.json_from_str, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::JsonFromInt => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.json_from_int, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::JsonFromFloat => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.json_from_float, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::JsonFromBool => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.json_from_bool, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::JsonStringify => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let f = module.declare_func_in_func(rt.json_stringify, builder.func);
                let call = builder.ins().call(f, &[v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Str);
            }
            Instr::JsonParse { err_slot } => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.json_parse, builder.func);
                let call = builder.ins().call(f, &[v, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Heap);
            }
            Instr::JsonGet { err_slot } => {
                let (key, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (obj, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.json_get, builder.func);
                let call = builder.ins().call(f, &[obj, key, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Heap);
            }
            Instr::JsonAt { err_slot } => {
                let (idx, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (arr, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.json_at, builder.func);
                let call = builder.ins().call(f, &[arr, idx, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Heap);
            }
            Instr::JsonAsString { err_slot } => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.json_as_string, builder.func);
                let call = builder.ins().call(f, &[v, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Str);
            }
            Instr::JsonAsInt { err_slot } => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.json_as_int, builder.func);
                let call = builder.ins().call(f, &[v, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Int);
            }
            Instr::JsonAsFloat { err_slot } => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.json_as_float, builder.func);
                let call = builder.ins().call(f, &[v, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Float);
            }
            Instr::JsonAsBool { err_slot } => {
                let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.json_as_bool, builder.func);
                let call = builder.ins().call(f, &[v, err_ptr]);
                let val = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                stack.push(val);
                tstack.push(Ty::Bool);
            }
            Instr::JsonSet { err_slot } => {
                let (val, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (key, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (obj, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.json_set, builder.func);
                builder.ins().call(f, &[obj, key, val, err_ptr]);
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
            }
            Instr::JsonPush { err_slot } => {
                let (val, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (arr, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let f = module.declare_func_in_func(rt.json_push, builder.func);
                builder.ins().call(f, &[arr, val, err_ptr]);
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
            }
            Instr::ArrayPush => {
                let (val, vty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (arr, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let raw = to_raw_i64(&mut builder, val, vty);
                let push_fn = module.declare_func_in_func(rt.array_push, builder.func);
                builder.ins().call(push_fn, &[arr, raw]);
            }
            Instr::NewMap {
                len,
                key_kind,
                val_kind,
            } => {
                let mut pairs: Vec<(
                    (cranelift_codegen::ir::Value, Ty),
                    (cranelift_codegen::ir::Value, Ty),
                )> = Vec::new();
                for _ in 0..*len {
                    let v = pop_typed(&mut stack, &mut tstack, &mut builder);
                    let k = pop_typed(&mut stack, &mut tstack, &mut builder);
                    pairs.push((k, v));
                }
                pairs.reverse();
                let kk_v = builder.ins().iconst(types::I64, val_kind_code(*key_kind));
                let vk_v = builder.ins().iconst(types::I64, val_kind_code(*val_kind));
                let new_fn = module.declare_func_in_func(rt.map_new, builder.func);
                let call = builder.ins().call(new_fn, &[kk_v, vk_v]);
                let handle = builder.inst_results(call)[0];
                let set_fn = module.declare_func_in_func(rt.map_set_init, builder.func);
                let k_heap_v = builder
                    .ins()
                    .iconst(types::I64, if *key_kind == ValKind::Heap { 1 } else { 0 });
                let v_heap_v = builder
                    .ins()
                    .iconst(types::I64, if *val_kind == ValKind::Heap { 1 } else { 0 });
                for ((kv, kt), (vv, vt)) in pairs {
                    let k_raw = to_raw_i64(&mut builder, kv, kt);
                    let v_raw = to_raw_i64(&mut builder, vv, vt);
                    builder
                        .ins()
                        .call(set_fn, &[handle, k_raw, v_raw, k_heap_v, v_heap_v]);
                }
                stack.push(handle);
                tstack.push(Ty::Heap);
            }
            Instr::MapGet {
                key_is_heap,
                val_kind,
                err_slot,
            } => {
                let (key, kty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (map_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let k_raw = to_raw_i64(&mut builder, key, kty);
                let k_heap_v = builder
                    .ins()
                    .iconst(types::I64, if *key_is_heap { 1 } else { 0 });
                let v_heap_v = builder
                    .ins()
                    .iconst(types::I64, if *val_kind == ValKind::Heap { 1 } else { 0 });
                let ss = builder.create_sized_stack_slot(StackSlotData::new(
                    StackSlotKind::ExplicitSlot,
                    8,
                    3,
                ));
                let zero = builder.ins().iconst(types::I64, 0);
                builder.ins().stack_store(ptr_type, zero, ss, 0);
                let err_ptr = builder.ins().stack_addr(ptr_type, ss, 0);
                let get_fn = module.declare_func_in_func(rt.map_get, builder.func);
                let call = builder
                    .ins()
                    .call(get_fn, &[map_h, k_raw, k_heap_v, v_heap_v, err_ptr]);
                let raw = builder.inst_results(call)[0];
                let err_val = builder.ins().stack_load(ptr_type, types::I64, ss, 0);
                builder.def_var(vars[*err_slot], err_val);
                let (val, ty) = from_raw_i64(&mut builder, raw, *val_kind);
                stack.push(val);
                tstack.push(ty);
            }
            Instr::MapSet {
                key_is_heap,
                val_is_heap,
            } => {
                let (val, vty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (key, kty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (map_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let k_raw = to_raw_i64(&mut builder, key, kty);
                let v_raw = to_raw_i64(&mut builder, val, vty);
                let k_heap_v = builder
                    .ins()
                    .iconst(types::I64, if *key_is_heap { 1 } else { 0 });
                let v_heap_v = builder
                    .ins()
                    .iconst(types::I64, if *val_is_heap { 1 } else { 0 });
                let set_fn = module.declare_func_in_func(rt.map_set, builder.func);
                builder
                    .ins()
                    .call(set_fn, &[map_h, k_raw, v_raw, k_heap_v, v_heap_v]);
            }
            Instr::MapHas { key_is_heap } => {
                let (key, kty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (map_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let k_raw = to_raw_i64(&mut builder, key, kty);
                let k_heap_v = builder
                    .ins()
                    .iconst(types::I64, if *key_is_heap { 1 } else { 0 });
                let has_fn = module.declare_func_in_func(rt.map_has, builder.func);
                let call = builder.ins().call(has_fn, &[map_h, k_raw, k_heap_v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Bool);
            }
            Instr::MapRemove {
                key_is_heap,
                val_is_heap,
            } => {
                let (key, kty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let (map_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let k_raw = to_raw_i64(&mut builder, key, kty);
                let k_heap_v = builder
                    .ins()
                    .iconst(types::I64, if *key_is_heap { 1 } else { 0 });
                let v_heap_v = builder
                    .ins()
                    .iconst(types::I64, if *val_is_heap { 1 } else { 0 });
                let rem_fn = module.declare_func_in_func(rt.map_remove, builder.func);
                let call = builder
                    .ins()
                    .call(rem_fn, &[map_h, k_raw, k_heap_v, v_heap_v]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Bool);
            }
            Instr::MapLen => {
                let (map_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let len_fn = module.declare_func_in_func(rt.map_len, builder.func);
                let call = builder.ins().call(len_fn, &[map_h]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Int);
            }
            Instr::MapKeys => {
                let (map_h, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let keys_fn = module.declare_func_in_func(rt.map_keys, builder.func);
                let call = builder.ins().call(keys_fn, &[map_h]);
                stack.push(builder.inst_results(call)[0]);
                tstack.push(Ty::Heap);
            }
            Instr::StepCheck => {
                let line = f.lines.get(i).copied().unwrap_or(1) as i64;
                let local = module.declare_data_in_func(src_file_id, builder.func);
                let fptr = builder.ins().symbol_value(ptr_type, local);
                let flen = builder.ins().iconst(types::I64, src_file_len);
                let lval = builder.ins().iconst(types::I64, line);
                let step_fn = module.declare_func_in_func(rt.step_check, builder.func);
                builder.ins().call(step_fn, &[fptr, flen, lval]);
            }
            Instr::Return => {
                let (v, _vty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                // Release all heap locals. The return value already owns its own ref.
                for (slot, ty) in local_tys.iter().enumerate().take(f.nlocals) {
                    if ty.is_heap() {
                        let val = builder.use_var(vars[slot]);
                        let callee = module.declare_func_in_func(rt.release, builder.func);
                        builder.ins().call(callee, &[val]);
                    }
                }
                if f.allow.is_some() {
                    let pop_fn = module.declare_func_in_func(rt.perm_pop, builder.func);
                    builder.ins().call(pop_fn, &[]);
                }
                if f.limit.is_some() {
                    let pop_fn = module.declare_func_in_func(rt.limit_pop, builder.func);
                    builder.ins().call(pop_fn, &[]);
                }
                let exit_fn = module.declare_func_in_func(rt.call_exit, builder.func);
                builder.ins().call(exit_fn, &[]);
                builder.ins().return_(&[v]);
                terminated = true;
            }
            Instr::ReturnVoid => {
                for (slot, ty) in local_tys.iter().enumerate().take(f.nlocals) {
                    if ty.is_heap() {
                        let val = builder.use_var(vars[slot]);
                        let callee = module.declare_func_in_func(rt.release, builder.func);
                        builder.ins().call(callee, &[val]);
                    }
                }
                if f.allow.is_some() {
                    let pop_fn = module.declare_func_in_func(rt.perm_pop, builder.func);
                    builder.ins().call(pop_fn, &[]);
                }
                if f.limit.is_some() {
                    let pop_fn = module.declare_func_in_func(rt.limit_pop, builder.func);
                    builder.ins().call(pop_fn, &[]);
                }
                let exit_fn = module.declare_func_in_func(rt.call_exit, builder.func);
                builder.ins().call(exit_fn, &[]);
                builder.ins().return_(&[]);
                terminated = true;
            }
        }
        i += 1;
    }

    if !terminated {
        if f.allow.is_some() {
            let pop_fn = module.declare_func_in_func(rt.perm_pop, builder.func);
            builder.ins().call(pop_fn, &[]);
        }
        if f.limit.is_some() {
            let pop_fn = module.declare_func_in_func(rt.limit_pop, builder.func);
            builder.ins().call(pop_fn, &[]);
        }
        let exit_fn = module.declare_func_in_func(rt.call_exit, builder.func);
        builder.ins().call(exit_fn, &[]);
        if ret != Ty::Void {
            let (v, _) = pop_typed(&mut stack, &mut tstack, &mut builder);
            builder.ins().return_(&[v]);
        } else {
            builder.ins().return_(&[]);
        }
    }

    builder.seal_all_blocks();
    builder.finalize(frontend_config);
    module
        .define_function(fid, &mut ctx)
        .map_err(|e| format!("define function '{}': {e}", f.name))?;
    module.clear_context(&mut ctx);
    Ok(())
}

fn pop_typed(
    stack: &mut Vec<cranelift_codegen::ir::Value>,
    tstack: &mut Vec<Ty>,
    builder: &mut FunctionBuilder,
) -> (cranelift_codegen::ir::Value, Ty) {
    let ty = tstack.pop().unwrap_or(Ty::Int);
    let v = stack.pop().unwrap_or_else(|| match ty {
        Ty::Float => builder.ins().f64const(0.0),
        _ => builder.ins().iconst(types::I64, 0),
    });
    (v, ty)
}

fn emit_int_binop(
    builder: &mut FunctionBuilder,
    op: BinOp,
    lhs: cranelift_codegen::ir::Value,
    rhs: cranelift_codegen::ir::Value,
) -> (cranelift_codegen::ir::Value, Ty) {
    match op {
        BinOp::Add => (builder.ins().iadd(lhs, rhs), Ty::Int),
        BinOp::Sub => (builder.ins().isub(lhs, rhs), Ty::Int),
        BinOp::Mul => (builder.ins().imul(lhs, rhs), Ty::Int),
        BinOp::Div => (builder.ins().sdiv(lhs, rhs), Ty::Int),
        BinOp::Rem => (builder.ins().srem(lhs, rhs), Ty::Int),
        BinOp::Eq => {
            let v = builder.ins().icmp(IntCC::Equal, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::Ne => {
            let v = builder.ins().icmp(IntCC::NotEqual, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::Lt => {
            let v = builder.ins().icmp(IntCC::SignedLessThan, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::Le => {
            let v = builder.ins().icmp(IntCC::SignedLessThanOrEqual, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::Gt => {
            let v = builder.ins().icmp(IntCC::SignedGreaterThan, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::Ge => {
            let v = builder
                .ins()
                .icmp(IntCC::SignedGreaterThanOrEqual, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::And | BinOp::Or => unreachable!("logical operators are lowered with branches"),
    }
}

fn emit_float_binop(
    builder: &mut FunctionBuilder,
    op: BinOp,
    lhs: cranelift_codegen::ir::Value,
    rhs: cranelift_codegen::ir::Value,
) -> (cranelift_codegen::ir::Value, Ty) {
    match op {
        BinOp::Add => (builder.ins().fadd(lhs, rhs), Ty::Float),
        BinOp::Sub => (builder.ins().fsub(lhs, rhs), Ty::Float),
        BinOp::Mul => (builder.ins().fmul(lhs, rhs), Ty::Float),
        BinOp::Div => (builder.ins().fdiv(lhs, rhs), Ty::Float),
        BinOp::Rem => (builder.ins().f64const(0.0), Ty::Float), // rejected before calling emit_float_binop
        BinOp::Eq => {
            let v = builder.ins().fcmp(FloatCC::Equal, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::Ne => {
            let v = builder.ins().fcmp(FloatCC::NotEqual, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::Lt => {
            let v = builder.ins().fcmp(FloatCC::LessThan, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::Le => {
            let v = builder.ins().fcmp(FloatCC::LessThanOrEqual, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::Gt => {
            let v = builder.ins().fcmp(FloatCC::GreaterThan, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::Ge => {
            let v = builder.ins().fcmp(FloatCC::GreaterThanOrEqual, lhs, rhs);
            (b2i(builder, v), Ty::Bool)
        }
        BinOp::And | BinOp::Or => unreachable!("logical operators are lowered with branches"),
    }
}

fn b2i(
    builder: &mut FunctionBuilder,
    v: cranelift_codegen::ir::Value,
) -> cranelift_codegen::ir::Value {
    builder.ins().uextend(types::I64, v)
}

fn emit_say(
    module: &mut ObjectModule,
    rt: &RtFuncs,
    builder: &mut FunctionBuilder,
    arg: cranelift_codegen::ir::Value,
    ty: Ty,
) {
    match ty {
        Ty::Int => {
            let callee = module.declare_func_in_func(rt.say_int, builder.func);
            builder.ins().call(callee, &[arg]);
        }
        Ty::Float => {
            let callee = module.declare_func_in_func(rt.say_float, builder.func);
            builder.ins().call(callee, &[arg]);
        }
        Ty::Bool => {
            let callee = module.declare_func_in_func(rt.say_bool, builder.func);
            builder.ins().call(callee, &[arg]);
        }
        Ty::Str => {
            let callee = module.declare_func_in_func(rt.say_string, builder.func);
            builder.ins().call(callee, &[arg]);
            let rel = module.declare_func_in_func(rt.release, builder.func);
            builder.ins().call(rel, &[arg]);
        }
        Ty::Heap => {
            let callee = module.declare_func_in_func(rt.say_heap, builder.func);
            builder.ins().call(callee, &[arg]);
            let rel = module.declare_func_in_func(rt.release, builder.func);
            builder.ins().call(rel, &[arg]);
        }
        Ty::Void => {
            let callee = module.declare_func_in_func(rt.say_int, builder.func);
            let z = builder.ins().iconst(types::I64, 0);
            builder.ins().call(callee, &[z]);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ir::{FunctionInstr, StructLayout};

    #[test]
    fn codegen_verifies_structs_arrays_float_div_and_release() {
        let structs = vec![StructLayout {
            name: "Item".to_string(),
            field_names: vec!["id".to_string(), "weight".to_string(), "name".to_string()],
            field_types: vec![ValType::Int, ValType::Float, ValType::Str],
        }];
        let instrs = vec![
            // Build Item { id: 1, weight: 2.5, name: "box" }
            Instr::PushInt(1),
            Instr::PushFloat(2.5),
            Instr::PushStr(0),
            Instr::NewStruct {
                struct_id: 0,
                nfields: 3,
            },
            Instr::SetVar(0),
            // Read float field and divide by 2.0 (checked fdiv)
            Instr::GetVar(0),
            Instr::GetField {
                offset: 1,
                kind: ValKind::Float,
            },
            Instr::PushFloat(2.0),
            Instr::BinOp(BinOp::Div),
            Instr::Pop,
            // Build [Item], push, len, get, release
            Instr::NewArray {
                len: 0,
                elem_kind: ValKind::Heap,
            },
            Instr::SetVar(1),
            Instr::GetVar(1),
            Instr::GetVar(0),
            Instr::ArrayPush,
            Instr::GetVar(1),
            Instr::ArrayLen,
            Instr::Pop,
            Instr::GetVar(1),
            Instr::PushInt(0),
            Instr::GetIndex {
                elem_kind: ValKind::Heap,
            },
            Instr::Pop,
            Instr::ReleaseVar(1),
            Instr::ReleaseVar(0),
            Instr::ReturnVoid,
        ];
        let lines = vec![1; instrs.len()];
        let prog = Program {
            source_file: "verify.krl".to_string(),
            string_table: vec!["box".to_string()],
            structs,
            has_limits: false,
            extern_funs: Vec::new(),
            functions: vec![FunctionInstr {
                name: "main".to_string(),
                params: vec![],
                param_types: vec![],
                ret: ValType::Void,
                is_fallible: false,
                limit: None,
                allow: None,
                instrs,
                lines,
                nlocals: 2,
                local_types: vec![
                    ValType::Struct(0),
                    ValType::Array(Box::new(ValType::Struct(0))),
                ],
            }],
        };
        let bytes = generate(&prog).expect("codegen should verify and emit object");
        assert!(bytes.len() > 256, "expected non-trivial object file");
    }

    #[test]
    fn codegen_rejects_float_remainder() {
        let instrs = vec![
            Instr::PushFloat(5.5),
            Instr::PushFloat(2.0),
            Instr::BinOp(BinOp::Rem),
            Instr::Pop,
            Instr::ReturnVoid,
        ];
        let prog = Program {
            source_file: "rem.krl".to_string(),
            string_table: vec![],
            structs: vec![],
            has_limits: false,
            extern_funs: Vec::new(),
            functions: vec![FunctionInstr {
                name: "main".to_string(),
                params: vec![],
                param_types: vec![],
                ret: ValType::Void,
                is_fallible: false,
                limit: None,
                allow: None,
                instrs,
                lines: vec![1; 5],
                nlocals: 0,
                local_types: vec![],
            }],
        };
        let err = generate(&prog).expect_err("float % must be rejected");
        assert!(err.contains('%'), "unexpected err: {err}");
    }
}
