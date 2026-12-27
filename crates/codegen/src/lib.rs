//! Kestrel code generator.
//!
//! Lowers Kestrel IR to a native Windows COFF object (x86_64) using Cranelift.
//! Int/float/bool are native Cranelift values. Strings are runtime handles
//! (reference-counted in the runtime).

use cranelift_codegen::ir::{
    condcodes::{FloatCC, IntCC},
    types, AbiParam, InstBuilder, UserFuncName,
};
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use ir::{Instr, Program, ValType};
use parser::BinOp;
use std::collections::HashMap;

struct RtFuncs {
    new_string: FuncId,
    str_retain: FuncId,
    str_release: FuncId,
    concat: FuncId,
    str_eq: FuncId,
    say_int: FuncId,
    say_float: FuncId,
    say_bool: FuncId,
    say_string: FuncId,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Ty {
    Int,
    Float,
    Bool,
    Str,
    Void,
}

fn map_ty(t: &ValType) -> Ty {
    match t {
        ValType::Int => Ty::Int,
        ValType::Float => Ty::Float,
        ValType::Bool => Ty::Bool,
        ValType::Str | ValType::Struct(_) | ValType::Array(_) => Ty::Str,
        ValType::Void => Ty::Void,
    }
}

fn cl_ty(t: Ty) -> types::Type {
    match t {
        Ty::Float => types::F64,
        _ => types::I64,
    }
}

pub fn generate(program: &Program) -> Result<Vec<u8>, String> {
    let mut flag_builder = settings::builder();
    flag_builder
        .set("is_pic", "false")
        .map_err(|e| format!("settings error: {e}"))?;
    let isa_builder = cranelift_codegen::isa::lookup(target_lexicon::Triple::host())
        .map_err(|e| format!("ISA lookup error: {e}"))?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| format!("ISA error: {e}"))?;
    let frontend_config = isa.frontend_config();
    let mut module = ObjectModule::new(
        ObjectBuilder::new(
            isa,
            "kestrel".to_string(),
            cranelift_module::default_libcall_names(),
        )
        .map_err(|e| format!("object builder error: {e}"))?,
    );

    let rt = declare_runtime(&mut module)?;

    let mut string_data_ids: Vec<DataId> = Vec::new();
    let mut string_lens: Vec<i64> = Vec::new();
    for (i, s) in program.string_table.iter().enumerate() {
        let name = format!("__kstr_{}", i);
        let data_id = module
            .declare_data(&name, Linkage::Local, false, false)
            .map_err(|e| format!("declare data: {e}"))?;
        let mut desc = DataDescription::new();
        desc.define(s.as_bytes().to_vec().into_boxed_slice());
        module
            .define_data(data_id, &desc)
            .map_err(|e| format!("define data: {e}"))?;
        string_data_ids.push(data_id);
        string_lens.push(s.len() as i64);
    }

    let mut func_ids: HashMap<String, FuncId> = HashMap::new();
    let mut func_sigs: HashMap<String, (Vec<Ty>, Ty)> = HashMap::new();
    for f in &program.functions {
        let mut sig = module.make_signature();
        sig.call_conv = CallConv::WindowsFastcall;
        let params: Vec<Ty> = f.param_types.iter().map(map_ty).collect();
        let ret = map_ty(&f.ret);
        for p in &params {
            sig.params.push(AbiParam::new(cl_ty(*p)));
        }
        if ret != Ty::Void {
            sig.returns.push(AbiParam::new(cl_ty(ret)));
        }
        let id = module
            .declare_function(&f.name, Linkage::Local, &sig)
            .map_err(|e| format!("declare function '{}': {e}", f.name))?;
        func_ids.insert(f.name.clone(), id);
        func_sigs.insert(f.name.clone(), (params, ret));
    }

    let mut entry_sig = module.make_signature();
    entry_sig.call_conv = CallConv::WindowsFastcall;
    let entry_id = module
        .declare_function("kestrel_entry", Linkage::Export, &entry_sig)
        .map_err(|e| format!("declare entry: {e}"))?;

    for f in &program.functions {
        let fid = *func_ids
            .get(&f.name)
            .ok_or_else(|| format!("missing func id for {}", f.name))?;
        let (params, ret) = func_sigs.get(&f.name).cloned().unwrap();
        define_function(
            &mut module,
            &rt,
            &func_ids,
            &func_sigs,
            &string_data_ids,
            &string_lens,
            f,
            fid,
            &params,
            ret,
            frontend_config,
        )?;
    }

    define_entry(
        &mut module,
        &func_ids,
        &func_sigs,
        entry_id,
        frontend_config,
    )?;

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
        sig.call_conv = CallConv::WindowsFastcall;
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
        new_string: mk(module, "kestrel_rt_new_string", &[ptr, i64t], Some(i64t))?,
        str_retain: mk(module, "kestrel_rt_str_retain", &[i64t], None)?,
        str_release: mk(module, "kestrel_rt_str_release", &[i64t], None)?,
        concat: mk(module, "kestrel_rt_concat", &[i64t, i64t], Some(i64t))?,
        str_eq: mk(module, "kestrel_rt_str_eq", &[i64t, i64t], Some(i64t))?,
        say_int: mk(module, "kestrel_rt_say_int", &[i64t], None)?,
        say_float: mk(module, "kestrel_rt_say_float", &[types::F64], None)?,
        say_bool: mk(module, "kestrel_rt_say_bool", &[i64t], None)?,
        say_string: mk(module, "kestrel_rt_say_string", &[i64t], None)?,
    })
}

fn define_entry(
    module: &mut ObjectModule,
    func_ids: &HashMap<String, FuncId>,
    func_sigs: &HashMap<String, (Vec<Ty>, Ty)>,
    entry_id: FuncId,
    frontend_config: cranelift_codegen::isa::TargetFrontendConfig,
) -> Result<(), String> {
    let mut ctx = module.make_context();
    ctx.func.signature.call_conv = CallConv::WindowsFastcall;
    let mut fb_ctx = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
    let block = builder.create_block();
    builder.switch_to_block(block);
    if let Some(&main_id) = func_ids.get("main") {
        let callee = module.declare_func_in_func(main_id, builder.func);
        let inst = builder.ins().call(callee, &[]);
        if let Some((_, ret)) = func_sigs.get("main") {
            if *ret != Ty::Void {
                let _ = builder.inst_results(inst).to_vec();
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

#[allow(clippy::too_many_arguments)]
fn define_function(
    module: &mut ObjectModule,
    rt: &RtFuncs,
    func_ids: &HashMap<String, FuncId>,
    func_sigs: &HashMap<String, (Vec<Ty>, Ty)>,
    string_data_ids: &[DataId],
    string_lens: &[i64],
    f: &ir::FunctionInstr,
    fid: FuncId,
    params: &[Ty],
    ret: Ty,
    frontend_config: cranelift_codegen::isa::TargetFrontendConfig,
) -> Result<(), String> {
    let mut ctx = module.make_context();
    ctx.func.signature.call_conv = CallConv::WindowsFastcall;
    for p in params {
        ctx.func.signature.params.push(AbiParam::new(cl_ty(*p)));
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
    // Init locals to default (important for strings so release is safe).
    for i in 0..f.nlocals {
        let v = match local_tys[i] {
            Ty::Float => builder.ins().f64const(0.0),
            _ => builder.ins().iconst(types::I64, 0),
        };
        builder.def_var(vars[i], v);
    }
    // Bind params.
    for (i, &slot) in f.params.iter().enumerate() {
        let val = builder.block_params(entry)[i];
        // For string params, we take ownership as-is (caller passes owned handle).
        builder.def_var(vars[slot], val);
    }

    let mut stack: Vec<cranelift_codegen::ir::Value> = Vec::new();
    let mut tstack: Vec<Ty> = Vec::new();
    let mut cur_block: Option<cranelift_codegen::ir::Block> = Some(entry);
    let mut terminated = false;

    let mut i: usize = 0;
    while i < n {
        if is_leader[i] && i != 0 {
            if !terminated {
                if let (Some(_cb), Some(&target)) = (cur_block, blocks.get(&i)) {
                    builder.ins().jump(target, &[]);
                }
            }
            let b = *blocks
                .get(&i)
                .ok_or_else(|| format!("missing block for {i}"))?;
            builder.switch_to_block(b);
            cur_block = Some(b);
            stack.clear();
            tstack.clear();
            terminated = false;
        }
        if terminated {
            i += 1;
            continue;
        }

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
                    let (res, out_ty) = emit_float_binop(&mut builder, *op, lhs, rhs);
                    stack.push(res);
                    tstack.push(out_ty);
                } else if lty == Ty::Str && *op == BinOp::Eq {
                    let callee = module.declare_func_in_func(rt.str_eq, builder.func);
                    let call = builder.ins().call(callee, &[lhs, rhs]);
                    stack.push(builder.inst_results(call)[0]);
                    tstack.push(Ty::Bool);
                } else if lty == Ty::Str && *op == BinOp::Ne {
                    let callee = module.declare_func_in_func(rt.str_eq, builder.func);
                    let call = builder.ins().call(callee, &[lhs, rhs]);
                    let eq = builder.inst_results(call)[0];
                    let one = builder.ins().iconst(types::I64, 1);
                    stack.push(builder.ins().bxor(eq, one));
                    tstack.push(Ty::Bool);
                } else {
                    let (res, out_ty) = emit_int_binop(&mut builder, *op, lhs, rhs);
                    stack.push(res);
                    tstack.push(out_ty);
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
                    let rty = sig.map(|(_, r)| r).unwrap_or(Ty::Void);
                    if rty != Ty::Void {
                        stack.push(builder.inst_results(inst)[0]);
                        tstack.push(rty);
                    }
                } else {
                    return Err(format!("unknown function in codegen: {func}"));
                }
            }
            Instr::Jump(target) => {
                let dest = *blocks
                    .get(target)
                    .ok_or_else(|| format!("bad jump target {target}"))?;
                builder.ins().jump(dest, &[]);
                terminated = true;
            }
            Instr::JumpIfFalse(target) => {
                let (cond, _cty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let zero = builder.ins().iconst(types::I64, 0);
                let is_false = builder.ins().icmp(IntCC::Equal, cond, zero);
                let dest = *blocks
                    .get(target)
                    .ok_or_else(|| format!("bad jump target {target}"))?;
                let fallthrough = *blocks
                    .get(&(i + 1))
                    .ok_or_else(|| format!("missing fallthrough after jump-if-false at {i}"))?;
                builder.ins().brif(is_false, dest, &[], fallthrough, &[]);
                terminated = true;
            }
            Instr::SetVar(slot) => {
                let (v, vty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                let slot_ty = local_tys.get(*slot).copied().unwrap_or(vty);
                if slot_ty == Ty::Str {
                    // release old value
                    let old = builder.use_var(vars[*slot]);
                    let callee = module.declare_func_in_func(rt.str_release, builder.func);
                    builder.ins().call(callee, &[old]);
                }
                builder.def_var(vars[*slot], v);
            }
            Instr::GetVar(slot) => {
                let v = builder.use_var(vars[*slot]);
                let slot_ty = local_tys.get(*slot).copied().unwrap_or(Ty::Int);
                if slot_ty == Ty::Str {
                    let callee = module.declare_func_in_func(rt.str_retain, builder.func);
                    builder.ins().call(callee, &[v]);
                }
                stack.push(v);
                tstack.push(slot_ty);
            }
            Instr::Pop => {
                let (v, vty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                if vty == Ty::Str {
                    let callee = module.declare_func_in_func(rt.str_release, builder.func);
                    builder.ins().call(callee, &[v]);
                }
            }
            Instr::Return => {
                let (v, vty) = pop_typed(&mut stack, &mut tstack, &mut builder);
                // Release all string locals. The return value already owns its own ref
                // (GetVar retains, PushStr/Concat produce owned refs), so this is safe
                // even when returning a string local.
                for (slot, ty) in local_tys.iter().enumerate().take(f.nlocals) {
                    if *ty == Ty::Str {
                        let val = builder.use_var(vars[slot]);
                        let callee = module.declare_func_in_func(rt.str_release, builder.func);
                        builder.ins().call(callee, &[val]);
                    }
                }
                let _ = vty;
                builder.ins().return_(&[v]);
                terminated = true;
            }
            Instr::ReturnVoid => {
                // Release string locals.
                for (slot, ty) in local_tys.iter().enumerate().take(f.nlocals) {
                    if *ty == Ty::Str {
                        let val = builder.use_var(vars[slot]);
                        let callee = module.declare_func_in_func(rt.str_release, builder.func);
                        builder.ins().call(callee, &[val]);
                    }
                }
                builder.ins().return_(&[]);
                terminated = true;
            }
            Instr::ReleaseVar(slot) => {
                let val = builder.use_var(vars[*slot]);
                let callee = module.declare_func_in_func(rt.str_release, builder.func);
                builder.ins().call(callee, &[val]);
                let zero = builder.ins().iconst(types::I64, 0);
                builder.def_var(vars[*slot], zero);
            }
            Instr::NewStruct { .. }
            | Instr::GetField { .. }
            | Instr::SetField { .. }
            | Instr::NewArray { .. }
            | Instr::GetIndex { .. }
            | Instr::SetIndex { .. }
            | Instr::ArrayLen
            | Instr::ArrayPush => {
                return Err(
                    "struct/array instructions are not implemented in codegen yet".to_string(),
                );
            }
        }
        i += 1;
    }

    if !terminated {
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
        BinOp::Rem => (builder.ins().fdiv(lhs, rhs), Ty::Float),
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
            let rel = module.declare_func_in_func(rt.str_release, builder.func);
            builder.ins().call(rel, &[arg]);
        }
        Ty::Void => {
            let callee = module.declare_func_in_func(rt.say_int, builder.func);
            let z = builder.ins().iconst(types::I64, 0);
            builder.ins().call(callee, &[z]);
        }
    }
}
