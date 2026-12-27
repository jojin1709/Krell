//! Kestrel code generator.
//!
//! Lowers Kestrel IR to a native COFF object (x86_64-pc-windows-msvc) using
//! Cranelift. The generated object exports `kestrel_entry`, which runs the
//! Kestrel `main` function.

use cranelift_codegen::ir::{AbiParam, InstBuilder, UserFuncName};
use cranelift_codegen::isa::CallConv;
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
use cranelift_module::{DataDescription, DataId, FuncId, Linkage, Module};
use cranelift_object::{ObjectBuilder, ObjectModule};
use ir::{Instr, Program};
use parser::BinOp;
use std::collections::HashMap;

struct RtFuncs {
    new_int: FuncId,
    new_float: FuncId,
    new_bool: FuncId,
    new_string: FuncId,
    concat: FuncId,
    binop: FuncId,
    neg: FuncId,
    not: FuncId,
    say: FuncId,
    truthy: FuncId,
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

    // String data.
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

    // Declare user functions.
    let mut func_ids: HashMap<String, FuncId> = HashMap::new();
    let mut func_returns: HashMap<String, bool> = HashMap::new();
    for f in &program.functions {
        let mut sig = module.make_signature();
        sig.call_conv = CallConv::WindowsFastcall;
        for _ in &f.params {
            sig.params
                .push(AbiParam::new(cranelift_codegen::ir::types::I64));
        }
        let returns_value = f.instrs.iter().any(|i| matches!(i, Instr::Return));
        if returns_value {
            sig.returns
                .push(AbiParam::new(cranelift_codegen::ir::types::I64));
        }
        let id = module
            .declare_function(&f.name, Linkage::Local, &sig)
            .map_err(|e| format!("declare function '{}': {e}", f.name))?;
        func_ids.insert(f.name.clone(), id);
        func_returns.insert(f.name.clone(), returns_value);
    }

    // Entry.
    let mut entry_sig = module.make_signature();
    entry_sig.call_conv = CallConv::WindowsFastcall;
    let entry_id = module
        .declare_function("kestrel_entry", Linkage::Export, &entry_sig)
        .map_err(|e| format!("declare entry: {e}"))?;

    // Define functions.
    for f in &program.functions {
        let fid = *func_ids
            .get(&f.name)
            .ok_or_else(|| format!("missing func id for {}", f.name))?;
        let returns_value = *func_returns.get(&f.name).unwrap_or(&false);
        define_function(
            &mut module,
            &rt,
            &func_ids,
            &func_returns,
            &string_data_ids,
            &string_lens,
            f,
            fid,
            returns_value,
            frontend_config,
        )?;
    }

    define_entry(
        &mut module,
        &func_ids,
        &func_returns,
        entry_id,
        frontend_config,
    )?;

    let product = module.finish();
    product.emit().map_err(|e| format!("emit: {e}"))
}

fn declare_runtime(module: &mut ObjectModule) -> Result<RtFuncs, String> {
    let ptr = module.target_config().pointer_type();
    let i64t = cranelift_codegen::ir::types::I64;

    let mk = |module: &mut ObjectModule,
              name: &str,
              params: &[cranelift_codegen::ir::Type],
              ret: bool|
     -> Result<FuncId, String> {
        let mut sig = module.make_signature();
        sig.call_conv = CallConv::WindowsFastcall;
        for &p in params {
            sig.params.push(AbiParam::new(p));
        }
        if ret {
            sig.returns.push(AbiParam::new(i64t));
        }
        module
            .declare_function(name, Linkage::Import, &sig)
            .map_err(|e| format!("declare {name}: {e}"))
    };

    Ok(RtFuncs {
        new_int: mk(module, "kestrel_rt_new_int", &[i64t], true)?,
        new_float: mk(module, "kestrel_rt_new_float", &[i64t], true)?,
        new_bool: mk(module, "kestrel_rt_new_bool", &[i64t], true)?,
        new_string: mk(module, "kestrel_rt_new_string", &[ptr, i64t], true)?,
        concat: mk(module, "kestrel_rt_concat", &[i64t, i64t], true)?,
        binop: mk(module, "kestrel_rt_binop", &[i64t, i64t, i64t], true)?,
        neg: mk(module, "kestrel_rt_neg", &[i64t], true)?,
        not: mk(module, "kestrel_rt_not", &[i64t], true)?,
        say: mk(module, "kestrel_rt_say", &[i64t], false)?,
        truthy: mk(module, "kestrel_rt_truthy", &[i64t], true)?,
    })
}

fn define_entry(
    module: &mut ObjectModule,
    func_ids: &HashMap<String, FuncId>,
    func_returns: &HashMap<String, bool>,
    entry_id: FuncId,
    frontend_config: cranelift_codegen::isa::TargetFrontendConfig,
) -> Result<(), String> {
    let mut ctx = module.make_context();
    ctx.func.signature.call_conv = CallConv::WindowsFastcall;

    let mut fb_ctx = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
    let block = builder.create_block();
    builder.switch_to_block(block);
    builder.seal_block(block);

    if let Some(&main_id) = func_ids.get("main") {
        let callee = module.declare_func_in_func(main_id, builder.func);
        let inst = builder.ins().call(callee, &[]);
        if *func_returns.get("main").unwrap_or(&false) {
            let _ = builder.inst_results(inst).to_vec();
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
    func_returns: &HashMap<String, bool>,
    string_data_ids: &[DataId],
    string_lens: &[i64],
    f: &ir::FunctionInstr,
    fid: FuncId,
    returns_value: bool,
    frontend_config: cranelift_codegen::isa::TargetFrontendConfig,
) -> Result<(), String> {
    let mut ctx = module.make_context();
    ctx.func.signature.call_conv = CallConv::WindowsFastcall;
    for _ in &f.params {
        ctx.func
            .signature
            .params
            .push(AbiParam::new(cranelift_codegen::ir::types::I64));
    }
    if returns_value {
        ctx.func
            .signature
            .returns
            .push(AbiParam::new(cranelift_codegen::ir::types::I64));
    }
    ctx.func.name = UserFuncName::user(0, fid.as_u32());

    let mut fb_ctx = FunctionBuilderContext::new();
    let mut builder = FunctionBuilder::new(&mut ctx.func, &mut fb_ctx);
    let i64t = cranelift_codegen::ir::types::I64;
    let ptr_type = module.target_config().pointer_type();

    // Determine leaders.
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
            Instr::Return | Instr::ReturnVoid => {}
            _ => {}
        }
    }

    // Create blocks for leaders.
    let mut blocks: HashMap<usize, cranelift_codegen::ir::Block> = HashMap::new();
    for (i, leader) in is_leader.iter().enumerate().take(n) {
        if *leader {
            blocks.insert(i, builder.create_block());
        }
    }

    // Declare local variables.
    let mut vars: Vec<Variable> = Vec::new();
    for _ in 0..f.nlocals {
        vars.push(builder.declare_var(i64t));
    }

    // Entry.
    let entry = *blocks.get(&0).ok_or_else(|| "empty function".to_string())?;
    builder.append_block_params_for_function_params(entry);
    builder.switch_to_block(entry);
    for (i, &slot) in f.params.iter().enumerate() {
        let val = builder.block_params(entry)[i];
        builder.def_var(vars[slot], val);
    }

    let mut stack: Vec<cranelift_codegen::ir::Value> = Vec::new();
    let mut cur_block: Option<cranelift_codegen::ir::Block> = Some(entry);
    let mut terminated = false;

    // Helper to ensure we're in a block.
    let mut i = 0usize;
    while i < n {
        if is_leader[i] && i != 0 {
            if !terminated {
                if let (Some(_cb), Some(&target)) = (cur_block, blocks.get(&i)) {
                    builder.ins().jump(target, &[]);
                    // sealed at end
                }
            } else if cur_block.is_some() {
                // block already terminated; seal it at end
            }
            let b = *blocks
                .get(&i)
                .ok_or_else(|| format!("missing block for {i}"))?;
            builder.switch_to_block(b);
            cur_block = Some(b);
            stack.clear();
            terminated = false;
        }

        if terminated {
            i += 1;
            continue;
        }

        match &f.instrs[i] {
            Instr::PushInt(v) => {
                let k = builder.ins().iconst(i64t, *v);
                let callee = module.declare_func_in_func(rt.new_int, builder.func);
                let call = builder.ins().call(callee, &[k]);
                stack.push(builder.inst_results(call)[0]);
            }
            Instr::PushFloat(v) => {
                let bits = v.to_bits() as i64;
                let k = builder.ins().iconst(i64t, bits);
                let callee = module.declare_func_in_func(rt.new_float, builder.func);
                let call = builder.ins().call(callee, &[k]);
                stack.push(builder.inst_results(call)[0]);
            }
            Instr::PushBool(v) => {
                let k = builder.ins().iconst(i64t, if *v { 1i64 } else { 0i64 });
                let callee = module.declare_func_in_func(rt.new_bool, builder.func);
                let call = builder.ins().call(callee, &[k]);
                stack.push(builder.inst_results(call)[0]);
            }
            Instr::PushStr(idx) => {
                let data_id = *string_data_ids
                    .get(*idx)
                    .ok_or_else(|| format!("bad string index {idx}"))?;
                let local = module.declare_data_in_func(data_id, builder.func);
                let ptr_val = builder.ins().symbol_value(ptr_type, local);
                let len_val = builder
                    .ins()
                    .iconst(i64t, *string_lens.get(*idx).unwrap_or(&0));
                let callee = module.declare_func_in_func(rt.new_string, builder.func);
                let call = builder.ins().call(callee, &[ptr_val, len_val]);
                stack.push(builder.inst_results(call)[0]);
            }
            Instr::BinOp(op) => {
                let rhs = stack.pop().unwrap_or_else(|| builder.ins().iconst(i64t, 0));
                let lhs = stack.pop().unwrap_or_else(|| builder.ins().iconst(i64t, 0));
                let op_code = match op {
                    BinOp::Add => 0i64,
                    BinOp::Sub => 1,
                    BinOp::Mul => 2,
                    BinOp::Div => 3,
                    BinOp::Rem => 4,
                    BinOp::Eq => 5,
                    BinOp::Ne => 6,
                    BinOp::Lt => 7,
                    BinOp::Le => 8,
                    BinOp::Gt => 9,
                    BinOp::Ge => 10,
                };
                let k = builder.ins().iconst(i64t, op_code);
                let callee = module.declare_func_in_func(rt.binop, builder.func);
                let call = builder.ins().call(callee, &[k, lhs, rhs]);
                stack.push(builder.inst_results(call)[0]);
            }
            Instr::Concat => {
                let rhs = stack.pop().unwrap_or_else(|| builder.ins().iconst(i64t, 0));
                let lhs = stack.pop().unwrap_or_else(|| builder.ins().iconst(i64t, 0));
                let callee = module.declare_func_in_func(rt.concat, builder.func);
                let call = builder.ins().call(callee, &[lhs, rhs]);
                stack.push(builder.inst_results(call)[0]);
            }
            Instr::Neg => {
                let v = stack.pop().unwrap_or_else(|| builder.ins().iconst(i64t, 0));
                let callee = module.declare_func_in_func(rt.neg, builder.func);
                let call = builder.ins().call(callee, &[v]);
                stack.push(builder.inst_results(call)[0]);
            }
            Instr::Not => {
                let v = stack.pop().unwrap_or_else(|| builder.ins().iconst(i64t, 0));
                let callee = module.declare_func_in_func(rt.not, builder.func);
                let call = builder.ins().call(callee, &[v]);
                stack.push(builder.inst_results(call)[0]);
            }
            Instr::Call { func, nargs } => {
                let mut args: Vec<cranelift_codegen::ir::Value> = Vec::new();
                for _ in 0..*nargs {
                    let v = stack.pop().unwrap_or_else(|| builder.ins().iconst(i64t, 0));
                    args.push(v);
                }
                args.reverse();

                if func == "say" {
                    let callee = module.declare_func_in_func(rt.say, builder.func);
                    let arg = args
                        .first()
                        .copied()
                        .unwrap_or_else(|| builder.ins().iconst(i64t, 0));
                    builder.ins().call(callee, &[arg]);
                    // say returns void, no push
                } else if let Some(&callee_id) = func_ids.get(func) {
                    let callee_ref = module.declare_func_in_func(callee_id, builder.func);
                    let inst = builder.ins().call(callee_ref, &args);
                    let ret = *func_returns.get(func).unwrap_or(&false);
                    if ret {
                        stack.push(builder.inst_results(inst)[0]);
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
                let _ = cur_block;
                terminated = true;
            }
            Instr::JumpIfFalse(target) => {
                let cond = stack.pop().unwrap_or_else(|| builder.ins().iconst(i64t, 0));
                let callee = module.declare_func_in_func(rt.truthy, builder.func);
                let call = builder.ins().call(callee, &[cond]);
                let truthy = builder.inst_results(call)[0];
                let zero = builder.ins().iconst(i64t, 0);
                let is_false = builder.ins().icmp(
                    cranelift_codegen::ir::condcodes::IntCC::Equal,
                    truthy,
                    zero,
                );
                let dest = *blocks
                    .get(target)
                    .ok_or_else(|| format!("bad jump target {target}"))?;
                let fallthrough = *blocks.get(&(i + 1)).ok_or_else(|| {
                    format!("missing fallthrough block after jump-if-false at {i}")
                })?;
                builder.ins().brif(is_false, dest, &[], fallthrough, &[]);
                let _ = cur_block;
                terminated = true;
            }
            Instr::SetVar(slot) => {
                let v = stack.pop().unwrap_or_else(|| builder.ins().iconst(i64t, 0));
                builder.def_var(vars[*slot], v);
            }
            Instr::GetVar(slot) => {
                let v = builder.use_var(vars[*slot]);
                stack.push(v);
            }
            Instr::Pop => {
                let _ = stack.pop();
            }
            Instr::Return => {
                let v = stack.pop().unwrap_or_else(|| builder.ins().iconst(i64t, 0));
                builder.ins().return_(&[v]);
                let _ = cur_block;
                terminated = true;
            }
            Instr::ReturnVoid => {
                builder.ins().return_(&[]);
                let _ = cur_block;
                terminated = true;
            }
        }

        i += 1;
    }

    if !terminated {
        // fallthrough end
        if returns_value {
            let v = stack.pop().unwrap_or_else(|| builder.ins().iconst(i64t, 0));
            builder.ins().return_(&[v]);
        } else {
            builder.ins().return_(&[]);
        }
        let _ = cur_block;
    }

    builder.seal_all_blocks();
    builder.finalize(frontend_config);
    module
        .define_function(fid, &mut ctx)
        .map_err(|e| format!("define function '{}': {e}", f.name))?;
    module.clear_context(&mut ctx);
    Ok(())
}
