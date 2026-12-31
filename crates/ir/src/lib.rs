//! Krell IR.
//!
//! A small stack-machine IR lowered from the typed AST. The IR is intentionally
//! simple: the type checker has already validated the program, so codegen and
//! the runtime can rely on the instruction shapes being well-typed.
//!
//! Milestone 2 extends the IR with structs, arrays, `for-in` loops (snapshotting
//! the array handle and length once), `ReleaseVar` for block/loop exit cleanup,
//! struct layout metadata, source filename, and per-instruction line numbers.

use parser::{
    AnnValue, BinOp, Expr, ExprKind, Function as AstFunction, Program as AstProgram, Stmt,
    StmtKind, TypeName, UnaryOp,
};
use std::collections::HashMap;

/// Runtime storage/formatting kind for an array element or struct field.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ValKind {
    Int,
    Float,
    Bool,
    Heap,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ValType {
    Int,
    Float,
    Bool,
    Str,
    Ptr,
    Struct(usize),
    Array(Box<ValType>),
    Map(Box<ValType>, Box<ValType>),
    Json,
    Void,
}

impl ValType {
    pub fn is_heap(&self) -> bool {
        matches!(
            self,
            ValType::Str
                | ValType::Struct(_)
                | ValType::Array(_)
                | ValType::Map(_, _)
                | ValType::Json
        )
    }

    pub fn val_kind(&self) -> ValKind {
        match self {
            ValType::Int | ValType::Ptr => ValKind::Int,
            ValType::Float => ValKind::Float,
            ValType::Bool => ValKind::Bool,
            ValType::Str
            | ValType::Struct(_)
            | ValType::Array(_)
            | ValType::Map(_, _)
            | ValType::Json => ValKind::Heap,
            ValType::Void => ValKind::Int,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StructLayout {
    pub name: String,
    pub field_names: Vec<String>,
    pub field_types: Vec<ValType>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Instr {
    PushInt(i64),
    PushFloat(f64),
    PushBool(bool),
    PushStr(usize),
    BinOp(BinOp),
    Concat,
    Neg,
    Not,
    Call {
        func: String,
        nargs: usize,
    },
    CallExtern {
        name: String,
        arg_types: Vec<ValType>,
        ret_type: ValType,
    },
    /// Call a fallible function, passing a hidden pointer to `err_slot` as the last arg.
    CallFallible {
        func: String,
        nargs: usize,
        err_slot: usize,
    },
    /// Pop error string handle, release all heap locals, store into caller's `err_out`, return dummy.
    Fail,
    /// Push bool: `local[err_slot] != 0`.
    IsErr(usize),
    /// Push error string handle from `local[err_slot]` and zero the slot (transfers ownership).
    TakeErr(usize),
    /// Release error string handle in `local[err_slot]` and zero the slot.
    DropErr(usize),
    /// Take `local[err_slot]`, release all heap locals, store into caller's `err_out`, return dummy.
    PropagateErr(usize),
    Jump(usize),
    JumpIfFalse(usize),
    SetVar(usize),
    GetVar(usize),
    /// Pop one value and discard it (releases if heap-typed).
    Pop,
    /// Release a heap local slot and reset it to 0 (safe before Return).
    ReleaseVar(usize),
    /// Pop `nfields` field values (in declaration order) and push a new struct handle.
    NewStruct {
        struct_id: usize,
        nfields: usize,
    },
    /// Pop a struct handle, read field at `offset` (retaining if heap), release struct handle, push field.
    GetField {
        offset: usize,
        kind: ValKind,
    },
    /// Pop new value and struct handle, release old field if heap, store new value, release struct handle.
    SetField {
        offset: usize,
        is_heap: bool,
    },
    /// Pop `len` element values and push a new array handle.
    NewArray {
        len: usize,
        elem_kind: ValKind,
    },
    /// Pop index and array handle, bounds-check, read element (retaining if heap), release array handle, push element.
    GetIndex {
        elem_kind: ValKind,
    },
    /// Pop new value, index, and array handle, bounds-check, release old element if heap, store new value, release array handle.
    SetIndex {
        elem_is_heap: bool,
    },
    /// Pop array handle, push its length as int, release array handle.
    ArrayLen,
    /// Pop value and array handle, append value (consuming it), release array handle.
    ArrayPush,
    /// Pop array handle, remove and push last element (panics on empty), release array handle.
    ArrayPop {
        elem_kind: ValKind,
    },
    /// Pop index and array handle, bounds-check, remove and push element, release array handle.
    ArrayRemoveAt {
        elem_kind: ValKind,
    },
    /// Pop int value and push newly allocated string representation.
    IntToStr,
    /// Pop float value and push newly allocated string representation.
    FloatToStr,
    /// Pop bool value and push newly allocated string representation.
    BoolToStr,
    /// Pop string handle, push Unicode scalar count (`chars().count()`), release handle.
    StrLen,
    /// Pop string handle, push trimmed string handle, release input.
    StrTrim,
    /// Pop string handle, push uppercase string handle, release input.
    StrToUpper,
    /// Pop string handle, push lowercase string handle, release input.
    StrToLower,
    /// Pop needle and haystack string handles, push bool, release both.
    StrContains,
    /// Pop prefix and string handles, push bool, release both.
    StrStartsWith,
    /// Pop suffix and string handles, push bool, release both.
    StrEndsWith,
    /// Pop count, start, and string handles, push Unicode char slice (panics out of range), release input.
    StrSubstr,
    /// Pop to, from, and string handles, push replaced string handle, release all.
    StrReplace,
    /// Pop sep and string handles, push `[string]` array, store err on empty sep into `err_slot`.
    StrSplit {
        err_slot: usize,
    },
    /// Pop string handle, parse as i64, store err into `err_slot`, push int.
    StrParseInt {
        err_slot: usize,
    },
    /// Pop string handle, parse as f64, store err into `err_slot`, push float.
    StrParseFloat {
        err_slot: usize,
    },
    MathAbsInt,
    MathAbsFloat,
    MathMinInt,
    MathMinFloat,
    MathMaxInt,
    MathMaxFloat,
    MathFloor,
    MathCeil,
    MathRound,
    MathSqrt,
    MathPow,
    IntToFloat,
    FloatToInt {
        err_slot: usize,
    },
    FileExists,
    ReadFile {
        err_slot: usize,
    },
    WriteFile {
        err_slot: usize,
    },
    AppendFile {
        err_slot: usize,
    },
    InputLine {
        err_slot: usize,
    },
    JsonObject,
    JsonArray,
    CollectCycles,
    GcStats,
    Sha256,
    HmacSha256,
    Base64Encode,
    Base64Decode {
        err_slot: usize,
    },
    FormatTimeIso,
    Spawn {
        func: String,
    },
    Join,
    JoinTimeout {
        err_slot: usize,
    },
    Scope {
        func: String,
    },
    Race {
        a: String,
        b: String,
    },
    MockFs,
    MockHttp,
    MockReset,
    PropSeed,
    PropInt,
    PropFloat,
    PropBool,
    PropString,
    PropIntArray,
    PropCheckInt {
        pred: String,
    },
    Args,
    TimeMs,
    Sleep,
    Env {
        err_slot: usize,
    },
    ListDir {
        err_slot: usize,
    },
    MakeDir {
        err_slot: usize,
    },
    DeleteFile {
        err_slot: usize,
    },
    HttpGet {
        err_slot: usize,
    },
    HttpPost {
        err_slot: usize,
    },
    HttpStreamOpen {
        err_slot: usize,
    },
    HttpStreamNext {
        err_slot: usize,
    },
    HttpStreamClose,
    HttpLastStatus,
    HttpRequestHeaders {
        err_slot: usize,
    },
    HttpServe {
        err_slot: usize,
    },
    TcpListen {
        err_slot: usize,
    },
    TcpAccept {
        err_slot: usize,
    },
    TcpRead {
        err_slot: usize,
    },
    TcpWrite {
        err_slot: usize,
    },
    TcpClose,
    CsvParse,
    RegexMatch,
    RegexReplace,
    JsonFromStr,
    JsonFromInt,
    JsonFromFloat,
    JsonFromBool,
    JsonStringify,
    JsonParse {
        err_slot: usize,
    },
    JsonGet {
        err_slot: usize,
    },
    JsonAt {
        err_slot: usize,
    },
    JsonAsString {
        err_slot: usize,
    },
    JsonAsInt {
        err_slot: usize,
    },
    JsonAsFloat {
        err_slot: usize,
    },
    JsonAsBool {
        err_slot: usize,
    },
    JsonSet {
        err_slot: usize,
    },
    JsonPush {
        err_slot: usize,
    },
    /// Pop `len` (key, val) pairs and push a new map handle.
    NewMap {
        len: usize,
        key_kind: ValKind,
        val_kind: ValKind,
    },
    /// Pop key and map handle, look up key (zero-alloc on hit), store err into `err_slot`, push value.
    MapGet {
        key_is_heap: bool,
        val_kind: ValKind,
        err_slot: usize,
    },
    /// Pop value, key, and map handle, insert/overwrite, release old value if overwritten, release map handle.
    MapSet {
        key_is_heap: bool,
        val_is_heap: bool,
    },
    /// Pop key and map handle, push bool if key exists, release both.
    MapHas {
        key_is_heap: bool,
    },
    /// Pop key and map handle, remove entry if present (releasing old key/val), push bool, release both.
    MapRemove {
        key_is_heap: bool,
        val_is_heap: bool,
    },
    /// Pop map handle, push its entry count as int, release map handle.
    MapLen,
    /// Pop map handle, push a new `[K]` array of keys in insertion order, release map handle.
    MapKeys,
    /// Increment/check the active `@limit(steps: ...)` counter on loop back-edges.
    /// Emitted only when the program contains at least one `@limit` annotation.
    StepCheck,
    /// Return from the current function. If the function returns a value,
    /// the value must already be on the stack (and will be consumed by codegen).
    /// Codegen releases all heap locals before returning.
    Return,
    /// Return with no value. Codegen releases all heap locals before returning.
    ReturnVoid,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LimitContract {
    pub max_memory: Option<u64>,
    pub max_steps: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FsPerm {
    Deny,
    AllowAll,
    Prefix(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AllowContract {
    pub fs_read: FsPerm,
    pub fs_write: FsPerm,
    pub net: bool,
}

#[derive(Debug, Clone)]
pub struct FunctionInstr {
    pub name: String,
    pub params: Vec<usize>,
    pub param_types: Vec<ValType>,
    pub ret: ValType,
    pub is_fallible: bool,
    pub limit: Option<LimitContract>,
    pub allow: Option<AllowContract>,
    pub instrs: Vec<Instr>,
    /// 1-based source line corresponding to each instruction in `instrs`.
    pub lines: Vec<usize>,
    pub nlocals: usize,
    pub local_types: Vec<ValType>,
}

#[derive(Debug, Clone)]
pub struct ExternFunIr {
    pub name: String,
    pub params: Vec<ValType>,
    pub ret: ValType,
}

#[derive(Debug, Clone)]
pub struct Program {
    pub source_file: String,
    pub string_table: Vec<String>,
    pub structs: Vec<StructLayout>,
    pub has_limits: bool,
    pub extern_funs: Vec<ExternFunIr>,
    pub functions: Vec<FunctionInstr>,
}

struct LoopCtx {
    /// `scope_heap_slots.len()` right before pushing the loop body scope.
    scope_depth: usize,
    break_jumps: Vec<usize>,
    continue_jumps: Vec<usize>,
}

#[derive(Debug, Clone)]
struct EnumIrMeta {
    struct_id: usize,
    nfields: usize,
    int_slot: Option<usize>,
    float_slot: Option<usize>,
    heap_slot: Option<usize>,
    variants: HashMap<String, (i64, Option<ValType>)>,
}

struct Lowerer {
    source_file: String,
    string_table: Vec<String>,
    string_index: HashMap<String, usize>,
    structs: Vec<StructLayout>,
    struct_ids: HashMap<String, usize>,
    enums: HashMap<String, HashMap<String, i64>>,
    enum_payload_meta: HashMap<String, EnumIrMeta>,
    scopes: Vec<HashMap<String, usize>>,
    scope_heap_slots: Vec<Vec<usize>>,
    loop_stack: Vec<LoopCtx>,
    types: HashMap<usize, ValType>,
    func_ret: HashMap<String, ValType>,
    func_fallible: HashMap<String, bool>,
    func_param_types: HashMap<String, Vec<ValType>>,
    extern_funs: HashMap<String, ExternFunIr>,
    cur_ret: Option<ValType>,
    next_slot: usize,
    instrs: Vec<Instr>,
    lines: Vec<usize>,
    cur_line: usize,
    local_types: Vec<ValType>,
    has_limits: bool,
    lambda_counter: usize,
    pending_lambdas: Vec<parser::Function>,
}

impl Lowerer {
    fn new(source_file: &str) -> Self {
        Self {
            source_file: source_file.to_string(),
            string_table: Vec::new(),
            string_index: HashMap::new(),
            structs: Vec::new(),
            struct_ids: HashMap::new(),
            enums: HashMap::new(),
            enum_payload_meta: HashMap::new(),
            scopes: vec![HashMap::new()],
            scope_heap_slots: vec![Vec::new()],
            loop_stack: Vec::new(),
            types: HashMap::new(),
            func_ret: HashMap::new(),
            func_fallible: HashMap::new(),
            func_param_types: HashMap::new(),
            extern_funs: HashMap::new(),
            cur_ret: None,
            next_slot: 0,
            instrs: Vec::new(),
            lines: Vec::new(),
            cur_line: 1,
            local_types: Vec::new(),
            has_limits: false,
            lambda_counter: 0,
            pending_lambdas: Vec::new(),
        }
    }

    fn resolve_type(&self, ty: &TypeName) -> Result<ValType, String> {
        match ty {
            TypeName::Int => Ok(ValType::Int),
            TypeName::Float => Ok(ValType::Float),
            TypeName::Bool => Ok(ValType::Bool),
            TypeName::String => Ok(ValType::Str),
            TypeName::Ptr => Ok(ValType::Ptr),
            TypeName::Named(name) => {
                if name == "json" {
                    return Ok(ValType::Json);
                }
                if self.enums.contains_key(name) {
                    return Ok(ValType::Int);
                }
                if let Some(meta) = self.enum_payload_meta.get(name) {
                    return Ok(ValType::Struct(meta.struct_id));
                }
                let &id = self
                    .struct_ids
                    .get(name)
                    .ok_or_else(|| format!("internal error: unknown struct '{}'", name))?;
                Ok(ValType::Struct(id))
            }
            TypeName::Qualified(module, name) => Err(format!(
                "internal error: unresolved module type '{}.{}'",
                module, name
            )),
            TypeName::Array(inner) => Ok(ValType::Array(Box::new(self.resolve_type(inner)?))),
            TypeName::Map(k, v) => Ok(ValType::Map(
                Box::new(self.resolve_type(k)?),
                Box::new(self.resolve_type(v)?),
            )),
            TypeName::Generic(name, args) => {
                let parts: Vec<String> = args.iter().map(parser::mangle_type_name_arg).collect();
                let mangled = format!("{name}__{}", parts.join("_"));
                self.resolve_type(&TypeName::Named(mangled))
            }
        }
    }

    fn push_scope(&mut self) {
        self.scopes.push(HashMap::new());
        self.scope_heap_slots.push(Vec::new());
    }

    fn pop_scope_and_release(&mut self) {
        self.scopes.pop();
        if let Some(slots) = self.scope_heap_slots.pop() {
            for slot in slots.into_iter().rev() {
                self.emit(Instr::ReleaseVar(slot));
            }
        }
    }

    fn emit_releases_down_to(&mut self, scope_depth: usize) {
        let mut to_release = Vec::new();
        for scope in self.scope_heap_slots.iter().skip(scope_depth).rev() {
            for &slot in scope.iter().rev() {
                to_release.push(slot);
            }
        }
        for slot in to_release {
            self.emit(Instr::ReleaseVar(slot));
        }
    }

    fn declare_name(&mut self, name: String, slot: usize, is_heap: bool) {
        if let Some(s) = self.scopes.last_mut() {
            s.insert(name, slot);
        }
        if is_heap {
            if let Some(hs) = self.scope_heap_slots.last_mut() {
                hs.push(slot);
            }
        }
    }

    fn lookup_name(&self, name: &str) -> Option<usize> {
        for s in self.scopes.iter().rev() {
            if let Some(&v) = s.get(name) {
                return Some(v);
            }
        }
        None
    }

    fn intern(&mut self, s: &str) -> usize {
        if let Some(&idx) = self.string_index.get(s) {
            return idx;
        }
        let idx = self.string_table.len();
        self.string_table.push(s.to_string());
        self.string_index.insert(s.to_string(), idx);
        idx
    }

    fn fresh_slot(&mut self, ty: ValType) -> usize {
        let s = self.next_slot;
        self.next_slot += 1;
        if self.local_types.len() <= s {
            self.local_types.resize(s + 1, ValType::Int);
        }
        self.local_types[s] = ty.clone();
        self.types.insert(s, ty);
        s
    }

    fn emit(&mut self, instr: Instr) {
        self.instrs.push(instr);
        self.lines.push(self.cur_line.max(1));
    }

    fn current(&self) -> usize {
        self.instrs.len()
    }

    fn patch(&mut self, idx: usize, target: usize) {
        match &mut self.instrs[idx] {
            Instr::Jump(t) | Instr::JumpIfFalse(t) => *t = target,
            _ => {}
        }
    }

    fn lower_program(mut self, program: &AstProgram) -> Result<Program, String> {
        // Pass 1: register struct IDs and enum variant tags.
        let mut extern_funs_out = Vec::new();
        for ef in &program.extern_funs {
            let mut ptypes = Vec::with_capacity(ef.params.len());
            for (_, pty, _) in &ef.params {
                ptypes.push(self.resolve_type(pty)?);
            }
            let ret = match &ef.ret {
                Some(rt) => self.resolve_type(rt)?,
                None => ValType::Void,
            };
            let ir_ef = ExternFunIr {
                name: ef.name.clone(),
                params: ptypes.clone(),
                ret: ret.clone(),
            };
            self.func_ret.insert(ef.name.clone(), ret);
            self.func_fallible.insert(ef.name.clone(), false);
            self.func_param_types.insert(ef.name.clone(), ptypes);
            self.extern_funs.insert(ef.name.clone(), ir_ef.clone());
            extern_funs_out.push(ir_ef);
        }
        for sd in &program.structs {
            let id = self.structs.len();
            self.struct_ids.insert(sd.name.clone(), id);
            self.structs.push(StructLayout {
                name: sd.name.clone(),
                field_names: Vec::new(),
                field_types: Vec::new(),
            });
        }
        // Pass 1b: reserve struct IDs for payload-bearing enums so structs & nested enums can reference them.
        let mut payload_enum_defs = Vec::new();
        for ed in &program.enums {
            let has_payload = ed.variants.iter().any(|v| v.payload.is_some());
            if !has_payload {
                let mut tags = HashMap::new();
                for (idx, v) in ed.variants.iter().enumerate() {
                    tags.insert(v.name.clone(), idx as i64);
                }
                self.enums.insert(ed.name.clone(), tags);
            } else {
                let id = self.structs.len();
                self.struct_ids.insert(ed.name.clone(), id);
                self.structs.push(StructLayout {
                    name: ed.name.clone(),
                    field_names: Vec::new(),
                    field_types: Vec::new(),
                });
                self.enum_payload_meta.insert(
                    ed.name.clone(),
                    EnumIrMeta {
                        struct_id: id,
                        nfields: 1,
                        int_slot: None,
                        float_slot: None,
                        heap_slot: None,
                        variants: HashMap::new(),
                    },
                );
                payload_enum_defs.push((id, ed.clone()));
            }
        }
        // Pass 2a: finalize payload enum layouts (slot 0 = tag, plus one slot per active ValKind).
        for (id, ed) in payload_enum_defs {
            let mut need_int = false;
            let mut need_float = false;
            let mut need_heap = false;
            let mut variants = HashMap::new();
            for (idx, v) in ed.variants.iter().enumerate() {
                let resolved = match &v.payload {
                    Some(pt) => {
                        let vt = self.resolve_type(pt)?;
                        match vt.val_kind() {
                            ValKind::Float => need_float = true,
                            ValKind::Heap => need_heap = true,
                            ValKind::Int | ValKind::Bool => need_int = true,
                        }
                        Some(vt)
                    }
                    None => None,
                };
                variants.insert(v.name.clone(), (idx as i64, resolved));
            }
            let mut field_names = vec!["__tag".to_string()];
            let mut field_types = vec![ValType::Int];
            let mut int_slot = None;
            let mut float_slot = None;
            let mut heap_slot = None;
            if need_int {
                int_slot = Some(field_types.len());
                field_names.push("__int".to_string());
                field_types.push(ValType::Int);
            }
            if need_float {
                float_slot = Some(field_types.len());
                field_names.push("__float".to_string());
                field_types.push(ValType::Float);
            }
            if need_heap {
                heap_slot = Some(field_types.len());
                field_names.push("__heap".to_string());
                field_types.push(ValType::Str);
            }
            let nfields = field_types.len();
            self.structs[id] = StructLayout {
                name: ed.name.clone(),
                field_names,
                field_types,
            };
            self.enum_payload_meta.insert(
                ed.name.clone(),
                EnumIrMeta {
                    struct_id: id,
                    nfields,
                    int_slot,
                    float_slot,
                    heap_slot,
                    variants,
                },
            );
        }
        // Pass 2: resolve struct field layouts.
        for (id, sd) in program.structs.iter().enumerate() {
            let mut field_names = Vec::with_capacity(sd.fields.len());
            let mut field_types = Vec::with_capacity(sd.fields.len());
            for f in &sd.fields {
                field_names.push(f.name.clone());
                field_types.push(self.resolve_type(&f.ty)?);
            }
            self.structs[id].field_names = field_names;
            self.structs[id].field_types = field_types;
        }

        // Synthesize `@derive(json)` helpers (`<Struct>__to_json` and `<Struct>_from_json`).
        let mut derived_json_names = std::collections::HashSet::new();
        for sd in &program.structs {
            if sd
                .annotations
                .iter()
                .any(|a| a.name == "derive" && a.args.iter().any(|(k, _, _, _)| k == "json"))
            {
                derived_json_names.insert(sd.name.clone());
            }
        }
        let mut derived_funcs: Vec<parser::Function> = Vec::new();
        for sd in &program.structs {
            if !derived_json_names.contains(&sd.name) {
                continue;
            }
            let sp = sd.name_span;
            let mk_var = |n: &str| parser::Expr {
                span: sp,
                kind: ExprKind::Var(n.to_string()),
            };
            let mk_call = |callee: &str, args: Vec<parser::Expr>| parser::Expr {
                span: sp,
                kind: ExprKind::Call {
                    callee: Box::new(mk_var(callee)),
                    args,
                },
            };
            // `<Struct>__to_json(self: <Struct>) -> json !`
            let mut to_body = vec![Stmt {
                span: sp,
                kind: StmtKind::Let {
                    name: "__obj".to_string(),
                    ty: Some(parser::TypeName::Named("json".to_string())),
                    expr: Box::new(mk_call("json_object", Vec::new())),
                },
            }];
            for f in &sd.fields {
                let field_expr = parser::Expr {
                    span: f.span,
                    kind: ExprKind::Field {
                        object: Box::new(mk_var("self")),
                        name: f.name.clone(),
                    },
                };
                let jval = match &f.ty {
                    parser::TypeName::Int => mk_call("json_from_int", vec![field_expr]),
                    parser::TypeName::Float => mk_call("json_from_float", vec![field_expr]),
                    parser::TypeName::Bool => mk_call("json_from_bool", vec![field_expr]),
                    parser::TypeName::String => mk_call("json_from_str", vec![field_expr]),
                    parser::TypeName::Named(n) if n == "json" => field_expr,
                    parser::TypeName::Named(nested) if derived_json_names.contains(nested) => {
                        parser::Expr {
                            span: f.span,
                            kind: ExprKind::Try {
                                expr: Box::new(parser::Expr {
                                    span: f.span,
                                    kind: ExprKind::Call {
                                        callee: Box::new(parser::Expr {
                                            span: f.span,
                                            kind: ExprKind::Field {
                                                object: Box::new(field_expr),
                                                name: "to_json".to_string(),
                                            },
                                        }),
                                        args: Vec::new(),
                                    },
                                }),
                            },
                        }
                    }
                    _ => field_expr,
                };
                to_body.push(Stmt {
                    span: f.span,
                    kind: StmtKind::ExprStmt {
                        expr: Box::new(parser::Expr {
                            span: f.span,
                            kind: ExprKind::Try {
                                expr: Box::new(mk_call(
                                    "json_set",
                                    vec![
                                        mk_var("__obj"),
                                        parser::Expr {
                                            span: f.span,
                                            kind: ExprKind::Str(f.name.clone()),
                                        },
                                        jval,
                                    ],
                                )),
                            },
                        }),
                    },
                });
            }
            to_body.push(Stmt {
                span: sp,
                kind: StmtKind::Return {
                    expr: Some(Box::new(mk_var("__obj"))),
                },
            });
            derived_funcs.push(parser::Function {
                name: format!("{}__to_json", sd.name),
                name_span: sp,
                params: vec![(
                    "self".to_string(),
                    parser::TypeName::Named(sd.name.clone()),
                    sp,
                )],
                ret: Some(parser::TypeName::Named("json".to_string())),
                is_fallible: true,
                is_pub: sd.is_pub,
                annotations: Vec::new(),
                type_params: Vec::new(),
                body: to_body,
            });

            // `<Struct>_from_json(j: json) -> <Struct> !`
            // Bind each parsed field to a local `let` so early `try` returns release prior heap fields.
            let mut from_body = Vec::with_capacity(sd.fields.len() + 1);
            let mut from_fields = Vec::with_capacity(sd.fields.len());
            for f in &sd.fields {
                let raw = parser::Expr {
                    span: f.span,
                    kind: ExprKind::Try {
                        expr: Box::new(mk_call(
                            "json_get",
                            vec![
                                mk_var("j"),
                                parser::Expr {
                                    span: f.span,
                                    kind: ExprKind::Str(f.name.clone()),
                                },
                            ],
                        )),
                    },
                };
                let parsed = match &f.ty {
                    parser::TypeName::Int => parser::Expr {
                        span: f.span,
                        kind: ExprKind::Try {
                            expr: Box::new(mk_call("json_as_int", vec![raw])),
                        },
                    },
                    parser::TypeName::Float => parser::Expr {
                        span: f.span,
                        kind: ExprKind::Try {
                            expr: Box::new(mk_call("json_as_float", vec![raw])),
                        },
                    },
                    parser::TypeName::Bool => parser::Expr {
                        span: f.span,
                        kind: ExprKind::Try {
                            expr: Box::new(mk_call("json_as_bool", vec![raw])),
                        },
                    },
                    parser::TypeName::String => parser::Expr {
                        span: f.span,
                        kind: ExprKind::Try {
                            expr: Box::new(mk_call("json_as_string", vec![raw])),
                        },
                    },
                    parser::TypeName::Named(n) if n == "json" => raw,
                    parser::TypeName::Named(nested) if derived_json_names.contains(nested) => {
                        parser::Expr {
                            span: f.span,
                            kind: ExprKind::Try {
                                expr: Box::new(mk_call(&format!("{nested}_from_json"), vec![raw])),
                            },
                        }
                    }
                    _ => raw,
                };
                let tmp = format!("__f_{}", f.name);
                from_body.push(Stmt {
                    span: f.span,
                    kind: StmtKind::Let {
                        name: tmp.clone(),
                        ty: Some(f.ty.clone()),
                        expr: Box::new(parsed),
                    },
                });
                from_fields.push((f.name.clone(), mk_var(&tmp), f.span));
            }
            from_body.push(Stmt {
                span: sp,
                kind: StmtKind::Return {
                    expr: Some(Box::new(parser::Expr {
                        span: sp,
                        kind: ExprKind::StructLit {
                            name: sd.name.clone(),
                            fields: from_fields,
                        },
                    })),
                },
            });
            derived_funcs.push(parser::Function {
                name: format!("{}_from_json", sd.name),
                name_span: sp,
                params: vec![(
                    "j".to_string(),
                    parser::TypeName::Named("json".to_string()),
                    sp,
                )],
                ret: Some(parser::TypeName::Named(sd.name.clone())),
                is_fallible: true,
                is_pub: sd.is_pub,
                annotations: Vec::new(),
                type_params: Vec::new(),
                body: from_body,
            });
        }

        // Register function signatures.
        for f in program.functions.iter().chain(derived_funcs.iter()) {
            let ret = match f.ret.as_ref() {
                Some(t) => self.resolve_type(t)?,
                None => ValType::Void,
            };
            self.func_ret.insert(f.name.clone(), ret);
            self.func_fallible.insert(f.name.clone(), f.is_fallible);
            let mut pts = Vec::new();
            for (_, ty, _) in &f.params {
                pts.push(self.resolve_type(ty)?);
            }
            self.func_param_types.insert(f.name.clone(), pts);
        }
        self.func_ret.insert("say".to_string(), ValType::Void);
        self.func_ret.insert("len".to_string(), ValType::Int);
        self.func_ret.insert("push".to_string(), ValType::Void);

        self.has_limits = program
            .functions
            .iter()
            .any(|f| f.annotations.iter().any(|a| a.name == "limit"));

        let mut functions = Vec::new();
        for f in program.functions.iter().chain(derived_funcs.iter()) {
            let func = self.lower_function(f)?;
            functions.push(func);
        }
        while !self.pending_lambdas.is_empty() {
            let batch = std::mem::take(&mut self.pending_lambdas);
            for lf in &batch {
                let func = self.lower_function(lf)?;
                functions.push(func);
            }
        }
        Ok(Program {
            source_file: self.source_file,
            string_table: self.string_table,
            structs: self.structs,
            has_limits: self.has_limits,
            extern_funs: extern_funs_out,
            functions,
        })
    }

    fn lower_function(&mut self, f: &AstFunction) -> Result<FunctionInstr, String> {
        self.scopes.clear();
        self.scopes.push(HashMap::new());
        self.scope_heap_slots.clear();
        self.scope_heap_slots.push(Vec::new());
        self.loop_stack.clear();
        self.types.clear();
        self.instrs.clear();
        self.lines.clear();
        self.cur_line = f.name_span.line.max(1);
        self.next_slot = 0;
        self.local_types.clear();
        self.cur_ret = self
            .func_ret
            .get(&f.name)
            .cloned()
            .filter(|t| *t != ValType::Void);

        let mut params = Vec::new();
        let mut param_types = Vec::new();
        for (name, ty, _sp) in &f.params {
            let vt = self.resolve_type(ty)?;
            let is_heap = vt.is_heap();
            let slot = self.fresh_slot(vt.clone());
            self.declare_name(name.clone(), slot, is_heap);
            params.push(slot);
            param_types.push(vt);
        }

        self.push_scope();
        for s in &f.body {
            self.lower_stmt(s)?;
        }
        let ret = self.func_ret.get(&f.name).cloned().unwrap_or(ValType::Void);
        let end_idx = self.instrs.len();
        let has_jump_to_end = self.instrs.iter().any(|ins| match ins {
            Instr::Jump(t) | Instr::JumpIfFalse(t) => *t == end_idx,
            _ => false,
        });
        let ends_with_return = !has_jump_to_end
            && matches!(
                self.instrs.last(),
                Some(Instr::Return) | Some(Instr::ReturnVoid)
            );
        if !ends_with_return {
            self.pop_scope_and_release();
            if ret != ValType::Void {
                match &ret {
                    ValType::Int | ValType::Ptr => self.emit(Instr::PushInt(0)),
                    ValType::Float => self.emit(Instr::PushFloat(0.0)),
                    ValType::Bool => self.emit(Instr::PushBool(false)),
                    ValType::Str => {
                        let idx = self.intern("");
                        self.emit(Instr::PushStr(idx));
                    }
                    ValType::Struct(id) => {
                        self.emit(Instr::PushInt(0));
                        let _ = id;
                    }
                    ValType::Array(_) | ValType::Map(_, _) | ValType::Json => {
                        self.emit(Instr::PushInt(0))
                    }
                    ValType::Void => {}
                }
                self.emit(Instr::Return);
            } else {
                self.emit(Instr::ReturnVoid);
            }
        } else {
            self.scopes.pop();
            self.scope_heap_slots.pop();
        }

        let limit = f.annotations.iter().find(|a| a.name == "limit").map(|ann| {
            let mut max_memory = None;
            let mut max_steps = None;
            for (k, _, v, _) in &ann.args {
                match (k.as_str(), v) {
                    ("memory", AnnValue::Size(n)) => max_memory = Some(*n),
                    ("memory", AnnValue::Int(n)) if *n > 0 => max_memory = Some(*n as u64),
                    ("steps", AnnValue::Int(n)) if *n > 0 => max_steps = Some(*n as u64),
                    _ => {}
                }
            }
            LimitContract {
                max_memory,
                max_steps,
            }
        });

        let allow = f.annotations.iter().find(|a| a.name == "allow").map(|ann| {
            let mut fs_read = FsPerm::Deny;
            let mut fs_write = FsPerm::Deny;
            let mut net = false;
            for (k, _, v, _) in &ann.args {
                match (k.as_str(), v) {
                    ("fs.read", AnnValue::Bool(true)) => fs_read = FsPerm::AllowAll,
                    ("fs.read", AnnValue::Bool(false)) => fs_read = FsPerm::Deny,
                    ("fs.read", AnnValue::Str(s)) => fs_read = FsPerm::Prefix(s.clone()),
                    ("fs.write", AnnValue::Bool(true)) => fs_write = FsPerm::AllowAll,
                    ("fs.write", AnnValue::Bool(false)) => fs_write = FsPerm::Deny,
                    ("fs.write", AnnValue::Str(s)) => fs_write = FsPerm::Prefix(s.clone()),
                    ("net", AnnValue::Bool(b)) => net = *b,
                    _ => {}
                }
            }
            AllowContract {
                fs_read,
                fs_write,
                net,
            }
        });

        Ok(FunctionInstr {
            name: f.name.clone(),
            params,
            param_types,
            ret,
            is_fallible: f.is_fallible,
            limit,
            allow,
            instrs: self.instrs.clone(),
            lines: self.lines.clone(),
            nlocals: self.next_slot,
            local_types: self.local_types.clone(),
        })
    }

    fn collect_expr_vars(
        e: &Expr,
        bound: &std::collections::HashSet<String>,
        out: &mut Vec<String>,
    ) {
        match &e.kind {
            ExprKind::Var(n) => {
                if !bound.contains(n) && !out.contains(n) {
                    out.push(n.clone());
                }
            }
            ExprKind::StructLit { fields, .. } => {
                for (_, fe, _) in fields {
                    Self::collect_expr_vars(fe, bound, out);
                }
            }
            ExprKind::ArrayLit { elements } => {
                for el in elements {
                    Self::collect_expr_vars(el, bound, out);
                }
            }
            ExprKind::MapLit { entries } => {
                for (k, v) in entries {
                    Self::collect_expr_vars(k, bound, out);
                    Self::collect_expr_vars(v, bound, out);
                }
            }
            ExprKind::Field { object, .. } => Self::collect_expr_vars(object, bound, out),
            ExprKind::Index { object, index } => {
                Self::collect_expr_vars(object, bound, out);
                Self::collect_expr_vars(index, bound, out);
            }
            ExprKind::Unary { operand, .. } => Self::collect_expr_vars(operand, bound, out),
            ExprKind::Binary { lhs, rhs, .. } => {
                Self::collect_expr_vars(lhs, bound, out);
                Self::collect_expr_vars(rhs, bound, out);
            }
            ExprKind::Call { callee, args } => {
                Self::collect_expr_vars(callee, bound, out);
                for a in args {
                    Self::collect_expr_vars(a, bound, out);
                }
            }
            ExprKind::Try { expr } => Self::collect_expr_vars(expr, bound, out),
            ExprKind::Or { expr, fallback } => {
                Self::collect_expr_vars(expr, bound, out);
                Self::collect_expr_vars(fallback, bound, out);
            }
            ExprKind::Catch {
                expr,
                err_name,
                body,
                ..
            } => {
                Self::collect_expr_vars(expr, bound, out);
                let mut inner = bound.clone();
                inner.insert(err_name.clone());
                Self::collect_stmt_vars_list(body, &mut inner, out);
            }
            ExprKind::Lambda { params, body, .. } => {
                let mut inner = bound.clone();
                for (p, _, _) in params {
                    inner.insert(p.clone());
                }
                Self::collect_stmt_vars_list(body, &mut inner, out);
            }
            ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_) | ExprKind::Bool(_) => {}
        }
    }

    fn collect_stmt_vars_list(
        stmts: &[Stmt],
        bound: &mut std::collections::HashSet<String>,
        out: &mut Vec<String>,
    ) {
        for s in stmts {
            match &s.kind {
                StmtKind::Let { name, expr, .. } | StmtKind::VarDecl { name, expr, .. } => {
                    Self::collect_expr_vars(expr, bound, out);
                    bound.insert(name.clone());
                }
                StmtKind::Assign { name, expr } => {
                    if !bound.contains(name) && !out.contains(name) {
                        out.push(name.clone());
                    }
                    Self::collect_expr_vars(expr, bound, out);
                }
                StmtKind::AssignPath { target, expr } => {
                    Self::collect_expr_vars(target, bound, out);
                    Self::collect_expr_vars(expr, bound, out);
                }
                StmtKind::ExprStmt { expr } | StmtKind::Fail { expr } => {
                    Self::collect_expr_vars(expr, bound, out);
                }
                StmtKind::Return { expr } => {
                    if let Some(e) = expr {
                        Self::collect_expr_vars(e, bound, out);
                    }
                }
                StmtKind::If {
                    cond,
                    then,
                    else_branch,
                } => {
                    Self::collect_expr_vars(cond, bound, out);
                    let mut tb = bound.clone();
                    Self::collect_stmt_vars_list(then, &mut tb, out);
                    if let Some(eb) = else_branch {
                        let mut b = bound.clone();
                        Self::collect_stmt_vars_list(eb, &mut b, out);
                    }
                }
                StmtKind::While { cond, body } => {
                    Self::collect_expr_vars(cond, bound, out);
                    let mut b = bound.clone();
                    Self::collect_stmt_vars_list(body, &mut b, out);
                }
                StmtKind::ForIn {
                    var_name,
                    iterable,
                    body,
                    ..
                } => {
                    Self::collect_expr_vars(iterable, bound, out);
                    let mut b = bound.clone();
                    b.insert(var_name.clone());
                    Self::collect_stmt_vars_list(body, &mut b, out);
                }
                StmtKind::Match { expr, arms } => {
                    Self::collect_expr_vars(expr, bound, out);
                    for a in arms {
                        let mut b = bound.clone();
                        Self::collect_stmt_vars_list(&a.body, &mut b, out);
                    }
                }
                StmtKind::Break | StmtKind::Continue => {}
            }
        }
    }

    fn val_type_to_type_name(&self, vt: &ValType) -> parser::TypeName {
        match vt {
            ValType::Int => parser::TypeName::Int,
            ValType::Float => parser::TypeName::Float,
            ValType::Bool => parser::TypeName::Bool,
            ValType::Str => parser::TypeName::String,
            ValType::Ptr => parser::TypeName::Ptr,
            ValType::Json => parser::TypeName::Named("json".to_string()),
            ValType::Struct(id) => parser::TypeName::Named(
                self.structs
                    .get(*id)
                    .map(|s| s.name.clone())
                    .unwrap_or_default(),
            ),
            ValType::Array(inner) => {
                parser::TypeName::Array(Box::new(self.val_type_to_type_name(inner)))
            }
            ValType::Map(k, v) => parser::TypeName::Map(
                Box::new(self.val_type_to_type_name(k)),
                Box::new(self.val_type_to_type_name(v)),
            ),
            ValType::Void => parser::TypeName::Int,
        }
    }

    fn capture_lambda_vars(
        &self,
        params: &[(String, parser::TypeName, parser::Span)],
        body: &[Stmt],
    ) -> Vec<(String, usize, ValType)> {
        let mut bound = std::collections::HashSet::new();
        for (p, _, _) in params {
            bound.insert(p.clone());
        }
        let mut free = Vec::new();
        Self::collect_stmt_vars_list(body, &mut bound, &mut free);
        let mut caps = Vec::new();
        for name in free {
            if let Some(slot) = self.lookup_name(&name) {
                if let Some(vt) = self.types.get(&slot).cloned() {
                    caps.push((name, slot, vt));
                }
            }
        }
        caps
    }

    fn lower_stmt(&mut self, s: &Stmt) -> Result<(), String> {
        let prev_line = self.cur_line;
        if s.span.line > 0 {
            self.cur_line = s.span.line;
        }
        let res = self.lower_stmt_inner(s);
        self.cur_line = prev_line;
        res
    }

    fn lower_stmt_inner(&mut self, s: &Stmt) -> Result<(), String> {
        match &s.kind {
            StmtKind::Let { name, ty, expr } | StmtKind::VarDecl { name, ty, expr } => {
                let expected = match ty.as_ref() {
                    Some(tn) => Some(self.resolve_type(tn)?),
                    None => None,
                };
                let (_known, inferred_ty) = self.lower_expr_expect(expr, expected.as_ref())?;
                let vt = expected.or(inferred_ty).unwrap_or(ValType::Int);
                let is_heap = vt.is_heap();
                let slot = self.fresh_slot(vt);
                self.declare_name(name.clone(), slot, is_heap);
                self.emit(Instr::SetVar(slot));
                Ok(())
            }
            StmtKind::Assign { name, expr } => {
                let slot = self
                    .lookup_name(name)
                    .ok_or_else(|| format!("internal error: unknown variable '{}'", name))?;
                let expected = self.types.get(&slot).cloned();
                let (_known, _ty) = self.lower_expr_expect(expr, expected.as_ref())?;
                self.emit(Instr::SetVar(slot));
                Ok(())
            }
            StmtKind::AssignPath { target, expr } => match &target.kind {
                ExprKind::Field { object, name } => {
                    let (_k, obj_ty) = self.lower_expr_expect(object, None)?;
                    let Some(ValType::Struct(struct_id)) = obj_ty else {
                        return Err("internal error: field write on non-struct".to_string());
                    };
                    let (offset, field_ty) = self.lookup_field(struct_id, name)?;
                    self.lower_expr_expect(expr, Some(&field_ty))?;
                    self.emit(Instr::SetField {
                        offset,
                        is_heap: field_ty.is_heap(),
                    });
                    Ok(())
                }
                ExprKind::Index { object, index } => {
                    let (_k, obj_ty) = self.lower_expr_expect(object, None)?;
                    match obj_ty {
                        Some(ValType::Array(elem_ty)) => {
                            self.lower_expr_expect(index, None)?;
                            self.lower_expr_expect(expr, Some(&elem_ty))?;
                            self.emit(Instr::SetIndex {
                                elem_is_heap: elem_ty.is_heap(),
                            });
                            Ok(())
                        }
                        Some(ValType::Map(key_ty, val_ty)) => {
                            self.lower_expr_expect(index, Some(&key_ty))?;
                            self.lower_expr_expect(expr, Some(&val_ty))?;
                            self.emit(Instr::MapSet {
                                key_is_heap: key_ty.is_heap(),
                                val_is_heap: val_ty.is_heap(),
                            });
                            Ok(())
                        }
                        _ => Err("internal error: index write on non-array/non-map".to_string()),
                    }
                }
                _ => Err("internal error: invalid AssignPath target".to_string()),
            },
            StmtKind::ExprStmt { expr } => {
                let (_known, ty) = self.lower_expr_expect(expr, None)?;
                // Pop only if expression produced a value (void calls produce nothing).
                if ty != Some(ValType::Void) {
                    self.emit(Instr::Pop);
                }
                Ok(())
            }
            StmtKind::Match { expr, arms } => {
                self.push_scope();
                let (_, scrut_ty) = self.lower_expr_expect(expr, None)?;
                let scrut_ty = scrut_ty.unwrap_or(ValType::Int);
                let is_heap = scrut_ty.is_heap();
                let tmp_slot = self.fresh_slot(scrut_ty);
                if is_heap {
                    if let Some(hs) = self.scope_heap_slots.last_mut() {
                        hs.push(tmp_slot);
                    }
                }
                self.emit(Instr::SetVar(tmp_slot));

                let mut end_jumps = Vec::new();
                for arm in arms {
                    match &arm.pattern {
                        parser::MatchPattern::Wildcard => {
                            self.push_scope();
                            for st in &arm.body {
                                self.lower_stmt(st)?;
                            }
                            self.pop_scope_and_release();
                            break;
                        }
                        pat => {
                            let mut arm_binding: Option<(String, ValType, usize)> = None;
                            match pat {
                                parser::MatchPattern::EnumVariant {
                                    enum_name,
                                    variant,
                                    binding,
                                } => {
                                    if let Some(meta) =
                                        self.enum_payload_meta.get(enum_name).cloned()
                                    {
                                        let (tag, payload_ty) = meta
                                            .variants
                                            .get(variant)
                                            .cloned()
                                            .ok_or_else(|| {
                                                format!(
                                                    "internal error: unknown enum variant '{enum_name}.{variant}'"
                                                )
                                            })?;
                                        self.emit(Instr::GetVar(tmp_slot));
                                        self.emit(Instr::GetField {
                                            offset: 0,
                                            kind: ValKind::Int,
                                        });
                                        self.emit(Instr::PushInt(tag));
                                        self.emit(Instr::BinOp(BinOp::Eq));
                                        if let (Some(bname), Some(pty)) = (binding, payload_ty) {
                                            let slot = match pty.val_kind() {
                                                ValKind::Float => meta.float_slot.unwrap_or(1),
                                                ValKind::Heap => meta.heap_slot.unwrap_or(1),
                                                ValKind::Int | ValKind::Bool => {
                                                    meta.int_slot.unwrap_or(1)
                                                }
                                            };
                                            arm_binding = Some((bname.clone(), pty, slot));
                                        }
                                    } else {
                                        self.emit(Instr::GetVar(tmp_slot));
                                        let tag = self
                                            .enums
                                            .get(enum_name)
                                            .and_then(|m| m.get(variant))
                                            .copied()
                                            .ok_or_else(|| {
                                                format!(
                                                    "internal error: unknown enum variant '{enum_name}.{variant}'"
                                                )
                                            })?;
                                        self.emit(Instr::PushInt(tag));
                                        self.emit(Instr::BinOp(BinOp::Eq));
                                    }
                                }
                                parser::MatchPattern::Int(n) => {
                                    self.emit(Instr::GetVar(tmp_slot));
                                    self.emit(Instr::PushInt(*n));
                                    self.emit(Instr::BinOp(BinOp::Eq));
                                }
                                parser::MatchPattern::Bool(b) => {
                                    self.emit(Instr::GetVar(tmp_slot));
                                    self.emit(Instr::PushBool(*b));
                                    self.emit(Instr::BinOp(BinOp::Eq));
                                }
                                parser::MatchPattern::Str(s) => {
                                    self.emit(Instr::GetVar(tmp_slot));
                                    let sid = self.intern(s);
                                    self.emit(Instr::PushStr(sid));
                                    self.emit(Instr::BinOp(BinOp::Eq));
                                }
                                parser::MatchPattern::Wildcard => unreachable!(),
                            }
                            let skip_arm = self.current();
                            self.emit(Instr::JumpIfFalse(usize::MAX));
                            self.push_scope();
                            if let Some((bname, pty, field_offset)) = arm_binding {
                                let kind = pty.val_kind();
                                let bslot = self.fresh_slot(pty.clone());
                                self.emit(Instr::GetVar(tmp_slot));
                                self.emit(Instr::GetField {
                                    offset: field_offset,
                                    kind,
                                });
                                self.emit(Instr::SetVar(bslot));
                                let is_heap = pty.is_heap();
                                self.declare_name(bname, bslot, is_heap);
                            }
                            for st in &arm.body {
                                self.lower_stmt(st)?;
                            }
                            self.pop_scope_and_release();
                            end_jumps.push(self.current());
                            self.emit(Instr::Jump(usize::MAX));
                            let next = self.current();
                            self.patch(skip_arm, next);
                        }
                    }
                }
                let end_target = self.current();
                for j in end_jumps {
                    self.patch(j, end_target);
                }
                self.pop_scope_and_release();
                Ok(())
            }
            StmtKind::If {
                cond,
                then,
                else_branch,
            } => {
                self.lower_expr_expect(cond, None)?;
                let jump_to_else = self.current();
                self.emit(Instr::JumpIfFalse(usize::MAX));
                self.push_scope();
                for st in then {
                    self.lower_stmt(st)?;
                }
                self.pop_scope_and_release();
                if let Some(else_stmts) = else_branch {
                    let jump_to_end = self.current();
                    self.emit(Instr::Jump(usize::MAX));
                    let else_target = self.current();
                    self.patch(jump_to_else, else_target);
                    self.push_scope();
                    for st in else_stmts {
                        self.lower_stmt(st)?;
                    }
                    self.pop_scope_and_release();
                    let end = self.current();
                    self.patch(jump_to_end, end);
                } else {
                    let end = self.current();
                    self.patch(jump_to_else, end);
                }
                Ok(())
            }
            StmtKind::While { cond, body } => {
                let start = self.current();
                self.lower_expr_expect(cond, None)?;
                let jump_out = self.current();
                self.emit(Instr::JumpIfFalse(usize::MAX));
                if self.has_limits {
                    self.emit(Instr::StepCheck);
                }
                let scope_depth = self.scope_heap_slots.len();
                self.loop_stack.push(LoopCtx {
                    scope_depth,
                    break_jumps: Vec::new(),
                    continue_jumps: Vec::new(),
                });
                self.push_scope();
                for st in body {
                    self.lower_stmt(st)?;
                }
                self.pop_scope_and_release();
                self.emit(Instr::Jump(start));
                let end = self.current();
                self.patch(jump_out, end);
                if let Some(ctx) = self.loop_stack.pop() {
                    for j in ctx.continue_jumps {
                        self.patch(j, start);
                    }
                    for j in ctx.break_jumps {
                        self.patch(j, end);
                    }
                }
                Ok(())
            }
            StmtKind::ForIn {
                var_name,
                iterable,
                body,
                ..
            } => {
                // Evaluate iterable once and snapshot both handle and initial length.
                // For maps, snapshot keys into a fresh `[K]` array in insertion order.
                let (_k, iter_ty) = self.lower_expr_expect(iterable, None)?;
                let elem_ty = match iter_ty {
                    Some(ValType::Array(et)) => et,
                    Some(ValType::Map(kt, _)) => {
                        self.emit(Instr::MapKeys);
                        kt
                    }
                    _ => {
                        return Err(
                            "internal error: for-in iterable must be an array or map".to_string()
                        );
                    }
                };
                let arr_slot = self.fresh_slot(ValType::Array(elem_ty.clone()));
                self.emit(Instr::SetVar(arr_slot));

                let len_slot = self.fresh_slot(ValType::Int);
                self.emit(Instr::GetVar(arr_slot));
                self.emit(Instr::ArrayLen);
                self.emit(Instr::SetVar(len_slot));

                let idx_slot = self.fresh_slot(ValType::Int);
                self.emit(Instr::PushInt(0));
                self.emit(Instr::SetVar(idx_slot));

                let start = self.current();
                self.emit(Instr::GetVar(idx_slot));
                self.emit(Instr::GetVar(len_slot));
                self.emit(Instr::BinOp(BinOp::Lt));
                let jump_out = self.current();
                self.emit(Instr::JumpIfFalse(usize::MAX));
                if self.has_limits {
                    self.emit(Instr::StepCheck);
                }

                let scope_depth = self.scope_heap_slots.len();
                self.loop_stack.push(LoopCtx {
                    scope_depth,
                    break_jumps: Vec::new(),
                    continue_jumps: Vec::new(),
                });

                self.push_scope();
                let elem_is_heap = elem_ty.is_heap();
                let x_slot = self.fresh_slot((*elem_ty).clone());
                self.declare_name(var_name.clone(), x_slot, elem_is_heap);
                self.emit(Instr::GetVar(arr_slot));
                self.emit(Instr::GetVar(idx_slot));
                self.emit(Instr::GetIndex {
                    elem_kind: elem_ty.val_kind(),
                });
                self.emit(Instr::SetVar(x_slot));

                for st in body {
                    self.lower_stmt(st)?;
                }
                self.pop_scope_and_release();

                let step = self.current();
                self.emit(Instr::GetVar(idx_slot));
                self.emit(Instr::PushInt(1));
                self.emit(Instr::BinOp(BinOp::Add));
                self.emit(Instr::SetVar(idx_slot));
                self.emit(Instr::Jump(start));

                let end = self.current();
                self.patch(jump_out, end);
                if let Some(ctx) = self.loop_stack.pop() {
                    for j in ctx.continue_jumps {
                        self.patch(j, step);
                    }
                    for j in ctx.break_jumps {
                        self.patch(j, end);
                    }
                }
                self.emit(Instr::ReleaseVar(arr_slot));
                Ok(())
            }
            StmtKind::Break => {
                let Some(depth) = self.loop_stack.last().map(|c| c.scope_depth) else {
                    return Err("internal error: 'break' outside loop".to_string());
                };
                self.emit_releases_down_to(depth);
                let jmp = self.current();
                self.emit(Instr::Jump(usize::MAX));
                if let Some(ctx) = self.loop_stack.last_mut() {
                    ctx.break_jumps.push(jmp);
                }
                Ok(())
            }
            StmtKind::Continue => {
                let Some(depth) = self.loop_stack.last().map(|c| c.scope_depth) else {
                    return Err("internal error: 'continue' outside loop".to_string());
                };
                self.emit_releases_down_to(depth);
                let jmp = self.current();
                self.emit(Instr::Jump(usize::MAX));
                if let Some(ctx) = self.loop_stack.last_mut() {
                    ctx.continue_jumps.push(jmp);
                }
                Ok(())
            }
            StmtKind::Fail { expr } => {
                self.lower_expr_expect(expr, None)?;
                self.emit(Instr::Fail);
                Ok(())
            }
            StmtKind::Return { expr } => {
                if let Some(e) = expr {
                    let expected = self.cur_ret.clone();
                    self.lower_expr_expect(e, expected.as_ref())?;
                    // Codegen releases all heap locals before returning the owned value.
                    self.emit(Instr::Return);
                } else {
                    self.emit(Instr::ReturnVoid);
                }
                Ok(())
            }
        }
    }

    fn lookup_field(&self, struct_id: usize, name: &str) -> Result<(usize, ValType), String> {
        let layout = self
            .structs
            .get(struct_id)
            .ok_or_else(|| format!("internal error: bad struct id {}", struct_id))?;
        let offset = layout
            .field_names
            .iter()
            .position(|f| f == name)
            .ok_or_else(|| {
                format!(
                    "internal error: struct '{}' has no field '{}'",
                    layout.name, name
                )
            })?;
        Ok((offset, layout.field_types[offset].clone()))
    }

    /// Lower an expression, leaving its value on the stack.
    /// Returns (known_string_index, value_type).
    fn lower_expr_expect(
        &mut self,
        e: &Expr,
        expected: Option<&ValType>,
    ) -> Result<(Option<usize>, Option<ValType>), String> {
        let prev_line = self.cur_line;
        if e.span.line > 0 {
            self.cur_line = e.span.line;
        }
        let res = self.lower_expr_inner(e, expected);
        self.cur_line = prev_line;
        res
    }

    fn lower_expr_inner(
        &mut self,
        e: &Expr,
        expected: Option<&ValType>,
    ) -> Result<(Option<usize>, Option<ValType>), String> {
        match &e.kind {
            ExprKind::Int(v) => {
                self.emit(Instr::PushInt(*v));
                Ok((None, Some(ValType::Int)))
            }
            ExprKind::Float(v) => {
                self.emit(Instr::PushFloat(*v));
                Ok((None, Some(ValType::Float)))
            }
            ExprKind::Bool(v) => {
                self.emit(Instr::PushBool(*v));
                Ok((None, Some(ValType::Bool)))
            }
            ExprKind::Str(s) => {
                let idx = self.intern(s);
                self.emit(Instr::PushStr(idx));
                Ok((Some(idx), Some(ValType::Str)))
            }
            ExprKind::Var(name) => {
                let slot = self
                    .lookup_name(name)
                    .ok_or_else(|| format!("internal error: unknown variable '{}'", name))?;
                self.emit(Instr::GetVar(slot));
                let ty = self.types.get(&slot).cloned();
                Ok((None, ty))
            }
            ExprKind::StructLit { name, fields } => {
                let &struct_id = self
                    .struct_ids
                    .get(name)
                    .ok_or_else(|| format!("internal error: unknown struct '{}'", name))?;
                let layout = self.structs[struct_id].clone();
                // Push field values in declaration order.
                for (i, fname) in layout.field_names.iter().enumerate() {
                    let Some((_, fexpr, _)) = fields.iter().find(|(n, _, _)| n == fname) else {
                        return Err(format!(
                            "internal error: missing field '{}' in struct '{}'",
                            fname, name
                        ));
                    };
                    self.lower_expr_expect(fexpr, Some(&layout.field_types[i]))?;
                }
                self.emit(Instr::NewStruct {
                    struct_id,
                    nfields: layout.field_names.len(),
                });
                Ok((None, Some(ValType::Struct(struct_id))))
            }
            ExprKind::ArrayLit { elements } => {
                let expected_elem = match expected {
                    Some(ValType::Array(inner)) => Some(inner.as_ref().clone()),
                    _ => None,
                };
                if elements.is_empty() {
                    let elem_ty = expected_elem.unwrap_or(ValType::Int);
                    self.emit(Instr::NewArray {
                        len: 0,
                        elem_kind: elem_ty.val_kind(),
                    });
                    return Ok((None, Some(ValType::Array(Box::new(elem_ty)))));
                }
                let mut elem_ty = expected_elem;
                for elem in elements {
                    let (_k, t) = self.lower_expr_expect(elem, elem_ty.as_ref())?;
                    if elem_ty.is_none() {
                        elem_ty = t;
                    }
                }
                let final_elem_ty = elem_ty.unwrap_or(ValType::Int);
                self.emit(Instr::NewArray {
                    len: elements.len(),
                    elem_kind: final_elem_ty.val_kind(),
                });
                Ok((None, Some(ValType::Array(Box::new(final_elem_ty)))))
            }
            ExprKind::MapLit { entries } => {
                let (exp_k, exp_v) = match expected {
                    Some(ValType::Map(k, v)) => {
                        (Some(k.as_ref().clone()), Some(v.as_ref().clone()))
                    }
                    _ => (None, None),
                };
                if entries.is_empty() {
                    let kt = exp_k.unwrap_or(ValType::Str);
                    let vt = exp_v.unwrap_or(ValType::Int);
                    self.emit(Instr::NewMap {
                        len: 0,
                        key_kind: kt.val_kind(),
                        val_kind: vt.val_kind(),
                    });
                    return Ok((None, Some(ValType::Map(Box::new(kt), Box::new(vt)))));
                }
                let mut kt = exp_k;
                let mut vt = exp_v;
                for (ke, ve) in entries {
                    let (_kk, k_inferred) = self.lower_expr_expect(ke, kt.as_ref())?;
                    if kt.is_none() {
                        kt = k_inferred;
                    }
                    let (_vk, v_inferred) = self.lower_expr_expect(ve, vt.as_ref())?;
                    if vt.is_none() {
                        vt = v_inferred;
                    }
                }
                let final_kt = kt.unwrap_or(ValType::Str);
                let final_vt = vt.unwrap_or(ValType::Int);
                self.emit(Instr::NewMap {
                    len: entries.len(),
                    key_kind: final_kt.val_kind(),
                    val_kind: final_vt.val_kind(),
                });
                Ok((
                    None,
                    Some(ValType::Map(Box::new(final_kt), Box::new(final_vt))),
                ))
            }
            ExprKind::Field { object, name } => {
                if let ExprKind::Var(enum_name) = &object.kind {
                    if let Some(tags) = self.enums.get(enum_name) {
                        let &tag = tags.get(name).ok_or_else(|| {
                            format!("internal error: unknown enum variant '{enum_name}.{name}'")
                        })?;
                        self.emit(Instr::PushInt(tag));
                        return Ok((None, Some(ValType::Int)));
                    }
                    if let Some(meta) = self.enum_payload_meta.get(enum_name).cloned() {
                        let (tag, _) = meta.variants.get(name).cloned().ok_or_else(|| {
                            format!("internal error: unknown enum variant '{enum_name}.{name}'")
                        })?;
                        self.emit(Instr::PushInt(tag));
                        if meta.int_slot.is_some() {
                            self.emit(Instr::PushInt(0));
                        }
                        if meta.float_slot.is_some() {
                            self.emit(Instr::PushFloat(0.0));
                        }
                        if meta.heap_slot.is_some() {
                            // Handle 0 is permanently reserved as null/no-op in ShardedStore.
                            self.emit(Instr::PushInt(0));
                        }
                        self.emit(Instr::NewStruct {
                            struct_id: meta.struct_id,
                            nfields: meta.nfields,
                        });
                        return Ok((None, Some(ValType::Struct(meta.struct_id))));
                    }
                }
                let (_k, obj_ty) = self.lower_expr_expect(object, None)?;
                let Some(ValType::Struct(struct_id)) = obj_ty else {
                    return Err("internal error: field read on non-struct".to_string());
                };
                let (offset, field_ty) = self.lookup_field(struct_id, name)?;
                self.emit(Instr::GetField {
                    offset,
                    kind: field_ty.val_kind(),
                });
                Ok((None, Some(field_ty)))
            }
            ExprKind::Index { object, index } => {
                let (_k, obj_ty) = self.lower_expr_expect(object, None)?;
                let Some(ValType::Array(elem_ty)) = obj_ty else {
                    return Err("internal error: index read on non-array".to_string());
                };
                self.lower_expr_expect(index, None)?;
                self.emit(Instr::GetIndex {
                    elem_kind: elem_ty.val_kind(),
                });
                Ok((None, Some(*elem_ty)))
            }
            ExprKind::Unary { op, operand } => {
                let (_k, ty) = self.lower_expr_expect(operand, None)?;
                match op {
                    UnaryOp::Neg => self.emit(Instr::Neg),
                    UnaryOp::Not => self.emit(Instr::Not),
                }
                Ok((None, ty))
            }
            ExprKind::Binary { op, lhs, rhs } => {
                if *op == BinOp::And {
                    let res_slot = self.fresh_slot(ValType::Bool);
                    self.lower_expr_expect(lhs, Some(&ValType::Bool))?;
                    let jump_false = self.current();
                    self.emit(Instr::JumpIfFalse(usize::MAX));
                    self.lower_expr_expect(rhs, Some(&ValType::Bool))?;
                    self.emit(Instr::SetVar(res_slot));
                    let jump_end = self.current();
                    self.emit(Instr::Jump(usize::MAX));
                    let false_label = self.current();
                    self.patch(jump_false, false_label);
                    self.emit(Instr::PushBool(false));
                    self.emit(Instr::SetVar(res_slot));
                    let end_label = self.current();
                    self.patch(jump_end, end_label);
                    self.emit(Instr::GetVar(res_slot));
                    return Ok((None, Some(ValType::Bool)));
                }
                if *op == BinOp::Or {
                    let res_slot = self.fresh_slot(ValType::Bool);
                    self.lower_expr_expect(lhs, Some(&ValType::Bool))?;
                    let jump_rhs = self.current();
                    self.emit(Instr::JumpIfFalse(usize::MAX));
                    self.emit(Instr::PushBool(true));
                    self.emit(Instr::SetVar(res_slot));
                    let jump_end = self.current();
                    self.emit(Instr::Jump(usize::MAX));
                    let rhs_label = self.current();
                    self.patch(jump_rhs, rhs_label);
                    self.lower_expr_expect(rhs, Some(&ValType::Bool))?;
                    self.emit(Instr::SetVar(res_slot));
                    let end_label = self.current();
                    self.patch(jump_end, end_label);
                    self.emit(Instr::GetVar(res_slot));
                    return Ok((None, Some(ValType::Bool)));
                }

                let (_lk, lty) = self.lower_expr_expect(lhs, None)?;
                let (_rk, rty) = self.lower_expr_expect(rhs, None)?;

                let is_string = lty == Some(ValType::Str) || rty == Some(ValType::Str);
                if *op == BinOp::Add && is_string {
                    self.emit(Instr::Concat);
                    return Ok((None, Some(ValType::Str)));
                }

                self.emit(Instr::BinOp(*op));
                let out_ty = match op {
                    BinOp::Add | BinOp::Sub | BinOp::Mul | BinOp::Div | BinOp::Rem => lty,
                    BinOp::Eq
                    | BinOp::Ne
                    | BinOp::Lt
                    | BinOp::Le
                    | BinOp::Gt
                    | BinOp::Ge
                    | BinOp::And
                    | BinOp::Or => Some(ValType::Bool),
                };
                Ok((None, out_ty))
            }
            ExprKind::Call { callee, args } => {
                // Payload enum variant constructor: `Option[int].Some(42)`
                if let ExprKind::Field {
                    object,
                    name: variant_name,
                } = &callee.kind
                {
                    if let ExprKind::Var(enum_name) = &object.kind {
                        if let Some(meta) = self.enum_payload_meta.get(enum_name).cloned() {
                            let (tag, payload_ty) =
                                meta.variants.get(variant_name).cloned().ok_or_else(|| {
                                    format!(
                                        "internal error: unknown enum variant '{enum_name}.{variant_name}'"
                                    )
                                })?;
                            let pty = payload_ty.ok_or_else(|| {
                                format!(
                                    "internal error: unit variant '{enum_name}.{variant_name}' called with args"
                                )
                            })?;
                            let active_kind = pty.val_kind();
                            self.emit(Instr::PushInt(tag));
                            if meta.int_slot.is_some() {
                                if matches!(active_kind, ValKind::Int | ValKind::Bool) {
                                    self.lower_expr_expect(&args[0], Some(&pty))?;
                                } else {
                                    self.emit(Instr::PushInt(0));
                                }
                            }
                            if meta.float_slot.is_some() {
                                if matches!(active_kind, ValKind::Float) {
                                    self.lower_expr_expect(&args[0], Some(&pty))?;
                                } else {
                                    self.emit(Instr::PushFloat(0.0));
                                }
                            }
                            if meta.heap_slot.is_some() {
                                if matches!(active_kind, ValKind::Heap) {
                                    self.lower_expr_expect(&args[0], Some(&pty))?;
                                } else {
                                    self.emit(Instr::PushInt(0));
                                }
                            }
                            self.emit(Instr::NewStruct {
                                struct_id: meta.struct_id,
                                nfields: meta.nfields,
                            });
                            return Ok((None, Some(ValType::Struct(meta.struct_id))));
                        }
                    }
                }
                if let ExprKind::Field {
                    object,
                    name: method_name,
                } = &callee.kind
                {
                    let (_k, obj_ty) = self.lower_expr_expect(object, None)?;
                    let prefix = match obj_ty {
                        Some(ValType::Struct(id)) => {
                            self.structs
                                .get(id)
                                .map(|s| s.name.clone())
                                .ok_or_else(|| format!("internal error: unknown struct id {id}"))?
                        }
                        _ => {
                            let mut found = None;
                            for ename in self.enums.keys() {
                                let cand = format!("{ename}__{method_name}");
                                if self.func_param_types.contains_key(&cand) {
                                    found = Some(ename.clone());
                                    break;
                                }
                            }
                            found.ok_or_else(|| {
                                format!(
                                    "internal error: cannot resolve receiver type for method '{method_name}'"
                                )
                            })?
                        }
                    };
                    let name = format!("{prefix}__{method_name}");
                    let param_tys = self.func_param_types.get(&name).cloned();
                    for (i, a) in args.iter().enumerate() {
                        let expected_arg = param_tys.as_ref().and_then(|pts| pts.get(i + 1));
                        self.lower_expr_expect(a, expected_arg)?;
                    }
                    let is_fall = self.func_fallible.get(&name).copied().unwrap_or(false);
                    if is_fall {
                        let err_slot = self.fresh_slot(ValType::Int);
                        self.emit(Instr::CallFallible {
                            func: name.clone(),
                            nargs: args.len() + 1,
                            err_slot,
                        });
                        return Err(format!(
                            "internal error: bare fallible method call '{}' without try/or/catch",
                            name
                        ));
                    }
                    self.emit(Instr::Call {
                        func: name.clone(),
                        nargs: args.len() + 1,
                    });
                    let ret = self.func_ret.get(&name).cloned().unwrap_or(ValType::Void);
                    return Ok((None, Some(ret)));
                }
                let name = match &callee.kind {
                    ExprKind::Var(n) => n.clone(),
                    _ => return Err("internal error: non-name call".to_string()),
                };
                if name == "reduce" && args.len() == 3 {
                    let (_, arr_ty_opt) = self.lower_expr_expect(&args[0], None)?;
                    let elem_ty = match &arr_ty_opt {
                        Some(ValType::Array(inner)) => (**inner).clone(),
                        _ => ValType::Int,
                    };
                    let elem_kind = elem_ty.val_kind();
                    let arr_slot = self.fresh_slot(ValType::Array(Box::new(elem_ty.clone())));
                    self.emit(Instr::SetVar(arr_slot));

                    let (_, init_ty_opt) = self.lower_expr_expect(&args[1], None)?;
                    let acc_ty = init_ty_opt.unwrap_or(ValType::Int);
                    let acc_slot = self.fresh_slot(acc_ty.clone());
                    self.emit(Instr::SetVar(acc_slot));

                    let (cb_name, cap_slots) = match &args[2].kind {
                        ExprKind::Lambda { params, ret, body } => {
                            let caps = self.capture_lambda_vars(params, body);
                            let id = self.lambda_counter;
                            self.lambda_counter += 1;
                            let lname = format!("__lambda_{id}");
                            let rty = match ret.as_ref() {
                                Some(t) => self.resolve_type(t)?,
                                None => acc_ty.clone(),
                            };
                            let mut all_params = params.clone();
                            let mut all_param_tys = vec![acc_ty.clone(), elem_ty.clone()];
                            let mut slots = Vec::with_capacity(caps.len());
                            for (cname, cslot, cvt) in caps {
                                all_params.push((
                                    cname,
                                    self.val_type_to_type_name(&cvt),
                                    args[2].span,
                                ));
                                all_param_tys.push(cvt);
                                slots.push(cslot);
                            }
                            self.func_ret.insert(lname.clone(), rty);
                            self.func_fallible.insert(lname.clone(), false);
                            self.func_param_types.insert(lname.clone(), all_param_tys);
                            self.pending_lambdas.push(parser::Function {
                                name: lname.clone(),
                                name_span: args[2].span,
                                params: all_params,
                                ret: ret.clone(),
                                is_fallible: false,
                                is_pub: false,
                                annotations: Vec::new(),
                                type_params: Vec::new(),
                                body: body.clone(),
                            });
                            (lname, slots)
                        }
                        ExprKind::Var(fn_name) => (fn_name.clone(), Vec::new()),
                        _ => return Err("internal error: invalid reduce callback".to_string()),
                    };

                    let len_slot = self.fresh_slot(ValType::Int);
                    self.emit(Instr::GetVar(arr_slot));
                    self.emit(Instr::ArrayLen);
                    self.emit(Instr::SetVar(len_slot));

                    let i_slot = self.fresh_slot(ValType::Int);
                    self.emit(Instr::PushInt(0));
                    self.emit(Instr::SetVar(i_slot));

                    let loop_start = self.current();
                    self.emit(Instr::GetVar(i_slot));
                    self.emit(Instr::GetVar(len_slot));
                    self.emit(Instr::BinOp(BinOp::Lt));
                    let exit_jmp = self.current();
                    self.emit(Instr::JumpIfFalse(usize::MAX));

                    self.emit(Instr::GetVar(acc_slot));
                    self.emit(Instr::GetVar(arr_slot));
                    self.emit(Instr::GetVar(i_slot));
                    self.emit(Instr::GetIndex { elem_kind });
                    for &cs in &cap_slots {
                        self.emit(Instr::GetVar(cs));
                    }
                    self.emit(Instr::Call {
                        func: cb_name,
                        nargs: 2 + cap_slots.len(),
                    });
                    self.emit(Instr::SetVar(acc_slot));

                    self.emit(Instr::GetVar(i_slot));
                    self.emit(Instr::PushInt(1));
                    self.emit(Instr::BinOp(BinOp::Add));
                    self.emit(Instr::SetVar(i_slot));
                    if self.has_limits {
                        self.emit(Instr::StepCheck);
                    }
                    self.emit(Instr::Jump(loop_start));
                    let after_loop = self.current();
                    self.patch(exit_jmp, after_loop);

                    self.emit(Instr::ReleaseVar(arr_slot));
                    self.emit(Instr::GetVar(acc_slot));
                    if acc_ty.is_heap() {
                        self.emit(Instr::ReleaseVar(acc_slot));
                    }
                    return Ok((None, Some(acc_ty)));
                }
                if (name == "map" || name == "filter") && args.len() == 2 {
                    let (_, arr_ty_opt) = self.lower_expr_expect(&args[0], None)?;
                    let elem_ty = match &arr_ty_opt {
                        Some(ValType::Array(inner)) => (**inner).clone(),
                        _ => ValType::Int,
                    };
                    let elem_kind = elem_ty.val_kind();
                    let arr_slot = self.fresh_slot(ValType::Array(Box::new(elem_ty.clone())));
                    self.emit(Instr::SetVar(arr_slot));

                    let (cb_name, cap_slots) = match &args[1].kind {
                        ExprKind::Lambda { params, ret, body } => {
                            let caps = self.capture_lambda_vars(params, body);
                            let id = self.lambda_counter;
                            self.lambda_counter += 1;
                            let lname = format!("__lambda_{id}");
                            let rty = match ret.as_ref() {
                                Some(t) => self.resolve_type(t)?,
                                None => ValType::Void,
                            };
                            let mut all_params = params.clone();
                            let mut all_param_tys = vec![elem_ty.clone()];
                            let mut slots = Vec::with_capacity(caps.len());
                            for (cname, cslot, cvt) in caps {
                                all_params.push((
                                    cname,
                                    self.val_type_to_type_name(&cvt),
                                    args[1].span,
                                ));
                                all_param_tys.push(cvt);
                                slots.push(cslot);
                            }
                            self.func_ret.insert(lname.clone(), rty);
                            self.func_fallible.insert(lname.clone(), false);
                            self.func_param_types.insert(lname.clone(), all_param_tys);
                            self.pending_lambdas.push(parser::Function {
                                name: lname.clone(),
                                name_span: args[1].span,
                                params: all_params,
                                ret: ret.clone(),
                                is_fallible: false,
                                is_pub: false,
                                annotations: Vec::new(),
                                type_params: Vec::new(),
                                body: body.clone(),
                            });
                            (lname, slots)
                        }
                        ExprKind::Var(fn_name) => (fn_name.clone(), Vec::new()),
                        _ => return Err("internal error: invalid map/filter callback".to_string()),
                    };

                    let out_elem_ty = if name == "filter" {
                        elem_ty.clone()
                    } else {
                        self.func_ret.get(&cb_name).cloned().unwrap_or(ValType::Int)
                    };
                    let out_elem_kind = out_elem_ty.val_kind();
                    let out_arr_ty = ValType::Array(Box::new(out_elem_ty));

                    let len_slot = self.fresh_slot(ValType::Int);
                    self.emit(Instr::GetVar(arr_slot));
                    self.emit(Instr::ArrayLen);
                    self.emit(Instr::SetVar(len_slot));

                    let out_slot = self.fresh_slot(out_arr_ty.clone());
                    self.emit(Instr::NewArray {
                        elem_kind: out_elem_kind,
                        len: 0,
                    });
                    self.emit(Instr::SetVar(out_slot));

                    let i_slot = self.fresh_slot(ValType::Int);
                    self.emit(Instr::PushInt(0));
                    self.emit(Instr::SetVar(i_slot));

                    let loop_start = self.current();
                    self.emit(Instr::GetVar(i_slot));
                    self.emit(Instr::GetVar(len_slot));
                    self.emit(Instr::BinOp(BinOp::Lt));
                    let exit_jmp = self.current();
                    self.emit(Instr::JumpIfFalse(usize::MAX));

                    if name == "map" {
                        self.emit(Instr::GetVar(out_slot));
                        self.emit(Instr::GetVar(arr_slot));
                        self.emit(Instr::GetVar(i_slot));
                        self.emit(Instr::GetIndex { elem_kind });
                        for &cs in &cap_slots {
                            self.emit(Instr::GetVar(cs));
                        }
                        self.emit(Instr::Call {
                            func: cb_name,
                            nargs: 1 + cap_slots.len(),
                        });
                        self.emit(Instr::ArrayPush);
                    } else {
                        self.emit(Instr::GetVar(arr_slot));
                        self.emit(Instr::GetVar(i_slot));
                        self.emit(Instr::GetIndex { elem_kind });
                        for &cs in &cap_slots {
                            self.emit(Instr::GetVar(cs));
                        }
                        self.emit(Instr::Call {
                            func: cb_name,
                            nargs: 1 + cap_slots.len(),
                        });
                        let skip_jmp = self.current();
                        self.emit(Instr::JumpIfFalse(usize::MAX));
                        self.emit(Instr::GetVar(out_slot));
                        self.emit(Instr::GetVar(arr_slot));
                        self.emit(Instr::GetVar(i_slot));
                        self.emit(Instr::GetIndex { elem_kind });
                        self.emit(Instr::ArrayPush);
                        let after_push = self.current();
                        self.patch(skip_jmp, after_push);
                    }

                    self.emit(Instr::GetVar(i_slot));
                    self.emit(Instr::PushInt(1));
                    self.emit(Instr::BinOp(BinOp::Add));
                    self.emit(Instr::SetVar(i_slot));
                    if self.has_limits {
                        self.emit(Instr::StepCheck);
                    }
                    self.emit(Instr::Jump(loop_start));
                    let after_loop = self.current();
                    self.patch(exit_jmp, after_loop);

                    self.emit(Instr::ReleaseVar(arr_slot));
                    self.emit(Instr::GetVar(out_slot));
                    self.emit(Instr::ReleaseVar(out_slot));
                    return Ok((None, Some(out_arr_ty)));
                }
                if name == "len" && args.len() == 1 {
                    let (_k, arg_ty) = self.lower_expr_expect(&args[0], None)?;
                    if matches!(arg_ty, Some(ValType::Map(_, _))) {
                        self.emit(Instr::MapLen);
                    } else if matches!(arg_ty, Some(ValType::Str)) {
                        self.emit(Instr::StrLen);
                    } else {
                        self.emit(Instr::ArrayLen);
                    }
                    return Ok((None, Some(ValType::Int)));
                }
                if matches!(name.as_str(), "trim" | "to_upper" | "to_lower") && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    match name.as_str() {
                        "trim" => self.emit(Instr::StrTrim),
                        "to_upper" => self.emit(Instr::StrToUpper),
                        _ => self.emit(Instr::StrToLower),
                    }
                    return Ok((None, Some(ValType::Str)));
                }
                if matches!(name.as_str(), "contains" | "starts_with" | "ends_with")
                    && args.len() == 2
                {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
                    match name.as_str() {
                        "contains" => self.emit(Instr::StrContains),
                        "starts_with" => self.emit(Instr::StrStartsWith),
                        _ => self.emit(Instr::StrEndsWith),
                    }
                    return Ok((None, Some(ValType::Bool)));
                }
                if name == "substr" && args.len() == 3 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Int))?;
                    self.lower_expr_expect(&args[2], Some(&ValType::Int))?;
                    self.emit(Instr::StrSubstr);
                    return Ok((None, Some(ValType::Str)));
                }
                if name == "replace" && args.len() == 3 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
                    self.lower_expr_expect(&args[2], Some(&ValType::Str))?;
                    self.emit(Instr::StrReplace);
                    return Ok((None, Some(ValType::Str)));
                }
                if name == "has" && args.len() == 2 {
                    let (_k, map_ty) = self.lower_expr_expect(&args[0], None)?;
                    let (key_ty, key_is_heap) = match map_ty {
                        Some(ValType::Map(kt, _)) => (Some(*kt.clone()), kt.is_heap()),
                        _ => (None, false),
                    };
                    self.lower_expr_expect(&args[1], key_ty.as_ref())?;
                    self.emit(Instr::MapHas { key_is_heap });
                    return Ok((None, Some(ValType::Bool)));
                }
                if name == "remove" && args.len() == 2 {
                    let (_k, map_ty) = self.lower_expr_expect(&args[0], None)?;
                    let (key_ty, key_is_heap, val_is_heap) = match map_ty {
                        Some(ValType::Map(kt, vt)) => {
                            (Some(*kt.clone()), kt.is_heap(), vt.is_heap())
                        }
                        _ => (None, false, false),
                    };
                    self.lower_expr_expect(&args[1], key_ty.as_ref())?;
                    self.emit(Instr::MapRemove {
                        key_is_heap,
                        val_is_heap,
                    });
                    return Ok((None, Some(ValType::Bool)));
                }
                if name == "keys" && args.len() == 1 {
                    let (_k, map_ty) = self.lower_expr_expect(&args[0], None)?;
                    let key_ty = match map_ty {
                        Some(ValType::Map(kt, _)) => *kt,
                        _ => ValType::Str,
                    };
                    self.emit(Instr::MapKeys);
                    return Ok((None, Some(ValType::Array(Box::new(key_ty)))));
                }
                if name == "abs" && args.len() == 1 {
                    let (_k, ty) = self.lower_expr_expect(&args[0], None)?;
                    if ty == Some(ValType::Float) {
                        self.emit(Instr::MathAbsFloat);
                        return Ok((None, Some(ValType::Float)));
                    }
                    self.emit(Instr::MathAbsInt);
                    return Ok((None, Some(ValType::Int)));
                }
                if (name == "min" || name == "max") && args.len() == 2 {
                    let (_k, ty) = self.lower_expr_expect(&args[0], None)?;
                    self.lower_expr_expect(&args[1], ty.as_ref())?;
                    let is_float = ty == Some(ValType::Float);
                    match (name.as_str(), is_float) {
                        ("min", false) => self.emit(Instr::MathMinInt),
                        ("min", true) => self.emit(Instr::MathMinFloat),
                        ("max", false) => self.emit(Instr::MathMaxInt),
                        _ => self.emit(Instr::MathMaxFloat),
                    }
                    return Ok((None, ty));
                }
                if matches!(name.as_str(), "floor" | "ceil" | "round" | "sqrt") && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Float))?;
                    match name.as_str() {
                        "floor" => self.emit(Instr::MathFloor),
                        "ceil" => self.emit(Instr::MathCeil),
                        "round" => self.emit(Instr::MathRound),
                        _ => self.emit(Instr::MathSqrt),
                    }
                    return Ok((None, Some(ValType::Float)));
                }
                if name == "pow" && args.len() == 2 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Float))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Float))?;
                    self.emit(Instr::MathPow);
                    return Ok((None, Some(ValType::Float)));
                }
                if name == "spawn" && args.len() == 1 {
                    match &args[0].kind {
                        ExprKind::Var(fn_name) => {
                            self.emit(Instr::Spawn {
                                func: fn_name.clone(),
                            });
                            return Ok((None, Some(ValType::Int)));
                        }
                        ExprKind::Lambda { params, ret, body } => {
                            let id = self.lambda_counter;
                            self.lambda_counter += 1;
                            let lname = format!("__spawn_lambda_{id}");
                            self.func_ret.insert(lname.clone(), ValType::Void);
                            self.func_fallible.insert(lname.clone(), false);
                            self.func_param_types.insert(lname.clone(), Vec::new());
                            self.pending_lambdas.push(parser::Function {
                                name: lname.clone(),
                                name_span: args[0].span,
                                params: params.clone(),
                                ret: ret.clone(),
                                is_fallible: false,
                                is_pub: false,
                                annotations: Vec::new(),
                                type_params: Vec::new(),
                                body: body.clone(),
                            });
                            self.emit(Instr::Spawn { func: lname });
                            return Ok((None, Some(ValType::Int)));
                        }
                        _ => {
                            return Err(
                                "internal error: spawn requires function identifier or lambda"
                                    .to_string(),
                            );
                        }
                    }
                }
                if name == "join" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
                    self.emit(Instr::Join);
                    return Ok((None, Some(ValType::Void)));
                }
                if name == "scope" && args.len() == 1 {
                    let func = match &args[0].kind {
                        ExprKind::Var(fn_name) => fn_name.clone(),
                        ExprKind::Lambda { params, ret, body } => {
                            let id = self.lambda_counter;
                            self.lambda_counter += 1;
                            let lname = format!("__scope_lambda_{id}");
                            self.func_ret.insert(lname.clone(), ValType::Void);
                            self.func_fallible.insert(lname.clone(), false);
                            self.func_param_types.insert(lname.clone(), Vec::new());
                            self.pending_lambdas.push(parser::Function {
                                name: lname.clone(),
                                name_span: args[0].span,
                                params: params.clone(),
                                ret: ret.clone(),
                                is_fallible: false,
                                is_pub: false,
                                annotations: Vec::new(),
                                type_params: Vec::new(),
                                body: body.clone(),
                            });
                            lname
                        }
                        _ => {
                            return Err(
                                "internal error: scope requires function identifier or lambda"
                                    .to_string(),
                            );
                        }
                    };
                    self.emit(Instr::Scope { func });
                    return Ok((None, Some(ValType::Void)));
                }
                if name == "race" && args.len() == 2 {
                    let mut names = Vec::with_capacity(2);
                    for arg in args {
                        let fname = match &arg.kind {
                            ExprKind::Var(fn_name) => fn_name.clone(),
                            ExprKind::Lambda { params, ret, body } => {
                                let id = self.lambda_counter;
                                self.lambda_counter += 1;
                                let lname = format!("__race_lambda_{id}");
                                self.func_ret.insert(lname.clone(), ValType::Void);
                                self.func_fallible.insert(lname.clone(), false);
                                self.func_param_types.insert(lname.clone(), Vec::new());
                                self.pending_lambdas.push(parser::Function {
                                    name: lname.clone(),
                                    name_span: arg.span,
                                    params: params.clone(),
                                    ret: ret.clone(),
                                    is_fallible: false,
                                    is_pub: false,
                                    annotations: Vec::new(),
                                    type_params: Vec::new(),
                                    body: body.clone(),
                                });
                                lname
                            }
                            _ => {
                                return Err(
                                    "internal error: race requires function identifiers or lambdas"
                                        .to_string(),
                                );
                            }
                        };
                        names.push(fname);
                    }
                    let b = names.pop().unwrap_or_default();
                    let a = names.pop().unwrap_or_default();
                    self.emit(Instr::Race { a, b });
                    return Ok((None, Some(ValType::Int)));
                }
                if name == "collect_cycles" && args.is_empty() {
                    self.emit(Instr::CollectCycles);
                    return Ok((None, Some(ValType::Int)));
                }
                if name == "gc_stats" && args.is_empty() {
                    self.emit(Instr::GcStats);
                    return Ok((
                        None,
                        Some(ValType::Map(Box::new(ValType::Str), Box::new(ValType::Int))),
                    ));
                }
                if name == "sha256" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.emit(Instr::Sha256);
                    return Ok((None, Some(ValType::Str)));
                }
                if name == "hmac_sha256" && args.len() == 2 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
                    self.emit(Instr::HmacSha256);
                    return Ok((None, Some(ValType::Str)));
                }
                if name == "base64_encode" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.emit(Instr::Base64Encode);
                    return Ok((None, Some(ValType::Str)));
                }
                if name == "format_time_iso" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
                    self.emit(Instr::FormatTimeIso);
                    return Ok((None, Some(ValType::Str)));
                }
                if name == "mock_fs" && args.len() == 2 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
                    self.emit(Instr::MockFs);
                    return Ok((None, Some(ValType::Void)));
                }
                if name == "mock_http" && args.len() == 2 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
                    self.emit(Instr::MockHttp);
                    return Ok((None, Some(ValType::Void)));
                }
                if name == "mock_reset" && args.is_empty() {
                    self.emit(Instr::MockReset);
                    return Ok((None, Some(ValType::Void)));
                }
                if name == "prop_seed" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
                    self.emit(Instr::PropSeed);
                    return Ok((None, Some(ValType::Void)));
                }
                if name == "prop_int" && args.len() == 2 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Int))?;
                    self.emit(Instr::PropInt);
                    return Ok((None, Some(ValType::Int)));
                }
                if name == "prop_float" && args.len() == 2 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Float))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Float))?;
                    self.emit(Instr::PropFloat);
                    return Ok((None, Some(ValType::Float)));
                }
                if name == "prop_bool" && args.is_empty() {
                    self.emit(Instr::PropBool);
                    return Ok((None, Some(ValType::Bool)));
                }
                if name == "prop_string" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
                    self.emit(Instr::PropString);
                    return Ok((None, Some(ValType::Str)));
                }
                if name == "prop_int_array" && args.len() == 3 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Int))?;
                    self.lower_expr_expect(&args[2], Some(&ValType::Int))?;
                    self.emit(Instr::PropIntArray);
                    return Ok((None, Some(ValType::Array(Box::new(ValType::Int)))));
                }
                if name == "prop_check_int" && args.len() == 5 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Int))?;
                    self.lower_expr_expect(&args[2], Some(&ValType::Int))?;
                    self.lower_expr_expect(&args[3], Some(&ValType::Int))?;
                    let pred = match &args[4].kind {
                        ExprKind::Var(fn_name) => fn_name.clone(),
                        ExprKind::Lambda { params, ret, body } => {
                            let id = self.lambda_counter;
                            self.lambda_counter += 1;
                            let lname = format!("__prop_lambda_{id}");
                            self.func_ret.insert(lname.clone(), ValType::Bool);
                            self.func_fallible.insert(lname.clone(), false);
                            self.func_param_types
                                .insert(lname.clone(), vec![ValType::Int]);
                            self.pending_lambdas.push(parser::Function {
                                name: lname.clone(),
                                name_span: args[4].span,
                                params: params.clone(),
                                ret: ret.clone(),
                                is_fallible: false,
                                is_pub: false,
                                annotations: Vec::new(),
                                type_params: Vec::new(),
                                body: body.clone(),
                            });
                            lname
                        }
                        _ => {
                            return Err(
                                "internal error: prop_check_int requires function identifier or lambda"
                                    .to_string(),
                            );
                        }
                    };
                    self.emit(Instr::PropCheckInt { pred });
                    return Ok((None, Some(ValType::Bool)));
                }
                if name == "args" && args.is_empty() {
                    self.emit(Instr::Args);
                    return Ok((None, Some(ValType::Array(Box::new(ValType::Str)))));
                }
                if name == "time_ms" && args.is_empty() {
                    self.emit(Instr::TimeMs);
                    return Ok((None, Some(ValType::Int)));
                }
                if name == "http_last_status" && args.is_empty() {
                    self.emit(Instr::HttpLastStatus);
                    return Ok((None, Some(ValType::Int)));
                }
                if name == "sleep" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
                    self.emit(Instr::Sleep);
                    return Ok((None, Some(ValType::Void)));
                }
                if name == "json_object" && args.is_empty() {
                    self.emit(Instr::JsonObject);
                    return Ok((None, Some(ValType::Json)));
                }
                if name == "json_array" && args.is_empty() {
                    self.emit(Instr::JsonArray);
                    return Ok((None, Some(ValType::Json)));
                }
                if name == "json_from_str" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.emit(Instr::JsonFromStr);
                    return Ok((None, Some(ValType::Json)));
                }
                if name == "json_from_int" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
                    self.emit(Instr::JsonFromInt);
                    return Ok((None, Some(ValType::Json)));
                }
                if name == "json_from_float" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Float))?;
                    self.emit(Instr::JsonFromFloat);
                    return Ok((None, Some(ValType::Json)));
                }
                if name == "json_from_bool" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Bool))?;
                    self.emit(Instr::JsonFromBool);
                    return Ok((None, Some(ValType::Json)));
                }
                if name == "json_stringify" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Json))?;
                    self.emit(Instr::JsonStringify);
                    return Ok((None, Some(ValType::Str)));
                }
                if name == "file_exists" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.emit(Instr::FileExists);
                    return Ok((None, Some(ValType::Bool)));
                }
                if name == "to_float" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
                    self.emit(Instr::IntToFloat);
                    return Ok((None, Some(ValType::Float)));
                }
                if name == "http_stream_close" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
                    self.emit(Instr::HttpStreamClose);
                    return Ok((None, Some(ValType::Void)));
                }
                if name == "tcp_close" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
                    self.emit(Instr::TcpClose);
                    return Ok((None, Some(ValType::Void)));
                }
                if name == "csv_parse" && args.len() == 1 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.emit(Instr::CsvParse);
                    return Ok((
                        None,
                        Some(ValType::Array(Box::new(ValType::Array(Box::new(
                            ValType::Str,
                        ))))),
                    ));
                }
                if name == "regex_match" && args.len() == 2 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
                    self.emit(Instr::RegexMatch);
                    return Ok((None, Some(ValType::Bool)));
                }
                if name == "regex_replace" && args.len() == 3 {
                    self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
                    self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
                    self.lower_expr_expect(&args[2], Some(&ValType::Str))?;
                    self.emit(Instr::RegexReplace);
                    return Ok((None, Some(ValType::Str)));
                }
                if name == "str" && args.len() == 1 {
                    let (_k, arg_ty) = self.lower_expr_expect(&args[0], None)?;
                    match arg_ty {
                        Some(ValType::Int) => self.emit(Instr::IntToStr),
                        Some(ValType::Float) => self.emit(Instr::FloatToStr),
                        Some(ValType::Bool) => self.emit(Instr::BoolToStr),
                        Some(ValType::Str) => {}
                        _ => {
                            return Err(
                                "internal error: str() expects int, float, bool, or string"
                                    .to_string(),
                            );
                        }
                    }
                    return Ok((None, Some(ValType::Str)));
                }
                if name == "pop" && args.len() == 1 {
                    let (_k, arr_ty) = self.lower_expr_expect(&args[0], None)?;
                    let elem_ty = match arr_ty {
                        Some(ValType::Array(inner)) => *inner,
                        _ => ValType::Int,
                    };
                    self.emit(Instr::ArrayPop {
                        elem_kind: elem_ty.val_kind(),
                    });
                    return Ok((None, Some(elem_ty)));
                }
                if name == "remove_at" && args.len() == 2 {
                    let (_k, arr_ty) = self.lower_expr_expect(&args[0], None)?;
                    let elem_ty = match arr_ty {
                        Some(ValType::Array(inner)) => *inner,
                        _ => ValType::Int,
                    };
                    self.lower_expr_expect(&args[1], Some(&ValType::Int))?;
                    self.emit(Instr::ArrayRemoveAt {
                        elem_kind: elem_ty.val_kind(),
                    });
                    return Ok((None, Some(elem_ty)));
                }
                if name == "push" && args.len() == 2 {
                    let (_k, arr_ty) = self.lower_expr_expect(&args[0], None)?;
                    let elem_ty = match arr_ty {
                        Some(ValType::Array(inner)) => Some(*inner),
                        _ => None,
                    };
                    self.lower_expr_expect(&args[1], elem_ty.as_ref())?;
                    self.emit(Instr::ArrayPush);
                    return Ok((None, Some(ValType::Void)));
                }
                let param_tys = self.func_param_types.get(&name).cloned();
                for (i, a) in args.iter().enumerate() {
                    let expected_arg = param_tys.as_ref().and_then(|pts| pts.get(i));
                    self.lower_expr_expect(a, expected_arg)?;
                }
                let is_fall = self.func_fallible.get(&name).copied().unwrap_or(false);
                if is_fall {
                    let err_slot = self.fresh_slot(ValType::Int);
                    self.emit(Instr::CallFallible {
                        func: name.clone(),
                        nargs: args.len(),
                        err_slot,
                    });
                    // Caller must immediately unwrap via Try/Or/Catch.
                    return Err(format!(
                        "internal error: bare fallible call '{}' without try/or/catch",
                        name
                    ));
                }
                if let Some(ef) = self.extern_funs.get(&name).cloned() {
                    self.emit(Instr::CallExtern {
                        name: ef.name,
                        arg_types: ef.params,
                        ret_type: ef.ret.clone(),
                    });
                    return Ok((None, Some(ef.ret)));
                }
                self.emit(Instr::Call {
                    func: name.clone(),
                    nargs: args.len(),
                });
                let ret = self.func_ret.get(&name).cloned().unwrap_or(ValType::Void);
                Ok((None, Some(ret)))
            }
            ExprKind::Try { expr } => {
                let (err_slot, ret_ty) = self.lower_fallible_call(expr)?;
                let is_void = ret_ty == ValType::Void;
                let val_slot = if !is_void {
                    let vs = self.fresh_slot(ret_ty.clone());
                    self.emit(Instr::SetVar(vs));
                    Some(vs)
                } else {
                    None
                };
                self.emit(Instr::IsErr(err_slot));
                let ok_jmp = self.current();
                self.emit(Instr::JumpIfFalse(usize::MAX));
                if let Some(vs) = val_slot {
                    if ret_ty.is_heap() {
                        self.emit(Instr::ReleaseVar(vs));
                    }
                }
                self.emit(Instr::PropagateErr(err_slot));
                let ok_label = self.current();
                self.patch(ok_jmp, ok_label);
                if let Some(vs) = val_slot {
                    self.emit(Instr::GetVar(vs));
                    if ret_ty.is_heap() {
                        self.emit(Instr::ReleaseVar(vs));
                    }
                }
                Ok((None, Some(ret_ty)))
            }
            ExprKind::Or { expr, fallback } => {
                let (err_slot, ret_ty) = self.lower_fallible_call(expr)?;
                let val_slot = self.fresh_slot(ret_ty.clone());
                self.emit(Instr::SetVar(val_slot));
                self.emit(Instr::IsErr(err_slot));
                let ok_jmp = self.current();
                self.emit(Instr::JumpIfFalse(usize::MAX));
                self.emit(Instr::DropErr(err_slot));
                self.lower_expr_expect(fallback, Some(&ret_ty))?;
                self.emit(Instr::SetVar(val_slot));
                let end_label = self.current();
                self.patch(ok_jmp, end_label);
                self.emit(Instr::GetVar(val_slot));
                if ret_ty.is_heap() {
                    self.emit(Instr::ReleaseVar(val_slot));
                }
                Ok((None, Some(ret_ty)))
            }
            ExprKind::Catch {
                expr,
                err_name,
                body,
                ..
            } => {
                let (err_slot, ret_ty) = self.lower_fallible_call(expr)?;
                let is_void = ret_ty == ValType::Void;
                let val_slot = if !is_void {
                    let vs = self.fresh_slot(ret_ty.clone());
                    self.emit(Instr::SetVar(vs));
                    Some(vs)
                } else {
                    None
                };
                self.emit(Instr::IsErr(err_slot));
                let ok_jmp = self.current();
                self.emit(Instr::JumpIfFalse(usize::MAX));
                if let Some(vs) = val_slot {
                    if ret_ty.is_heap() {
                        self.emit(Instr::ReleaseVar(vs));
                    }
                }
                self.push_scope();
                let err_var_slot = self.fresh_slot(ValType::Str);
                self.declare_name(err_name.clone(), err_var_slot, true);
                self.emit(Instr::TakeErr(err_slot));
                self.emit(Instr::SetVar(err_var_slot));
                for st in body {
                    self.lower_stmt(st)?;
                }
                self.pop_scope_and_release();
                let ok_label = self.current();
                self.patch(ok_jmp, ok_label);
                if let Some(vs) = val_slot {
                    self.emit(Instr::GetVar(vs));
                    if ret_ty.is_heap() {
                        self.emit(Instr::ReleaseVar(vs));
                    }
                }
                Ok((None, Some(ret_ty)))
            }
            ExprKind::Lambda { .. } => {
                Err("internal error: standalone lambda not supported".to_string())
            }
        }
    }

    fn lower_fallible_call(&mut self, expr: &Expr) -> Result<(usize, ValType), String> {
        if let ExprKind::Index { object, index } = &expr.kind {
            let (_k, obj_ty) = self.lower_expr_expect(object, None)?;
            let Some(ValType::Map(key_ty, val_ty)) = obj_ty else {
                return Err("internal error: expected map lookup in fallible context".to_string());
            };
            self.lower_expr_expect(index, Some(&key_ty))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::MapGet {
                key_is_heap: key_ty.is_heap(),
                val_kind: val_ty.val_kind(),
                err_slot,
            });
            return Ok((err_slot, *val_ty));
        }
        let ExprKind::Call { callee, args } = &expr.kind else {
            return Err("internal error: expected fallible function call".to_string());
        };
        if let ExprKind::Field {
            object,
            name: method_name,
        } = &callee.kind
        {
            let (_k, obj_ty) = self.lower_expr_expect(object, None)?;
            let prefix = match obj_ty {
                Some(ValType::Struct(id)) => self
                    .structs
                    .get(id)
                    .map(|s| s.name.clone())
                    .ok_or_else(|| format!("internal error: unknown struct id {id}"))?,
                _ => {
                    let mut found = None;
                    for ename in self.enums.keys() {
                        let cand = format!("{ename}__{method_name}");
                        if self.func_param_types.contains_key(&cand) {
                            found = Some(ename.clone());
                            break;
                        }
                    }
                    found.ok_or_else(|| {
                        format!(
                            "internal error: cannot resolve receiver type for fallible method '{method_name}'"
                        )
                    })?
                }
            };
            let mangled = format!("{prefix}__{method_name}");
            let param_tys = self.func_param_types.get(&mangled).cloned();
            for (i, a) in args.iter().enumerate() {
                let expected_arg = param_tys.as_ref().and_then(|pts| pts.get(i + 1));
                self.lower_expr_expect(a, expected_arg)?;
            }
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::CallFallible {
                func: mangled.clone(),
                nargs: args.len() + 1,
                err_slot,
            });
            let ret = self
                .func_ret
                .get(&mangled)
                .cloned()
                .unwrap_or(ValType::Void);
            return Ok((err_slot, ret));
        }
        let ExprKind::Var(name) = &callee.kind else {
            return Err("internal error: non-name call".to_string());
        };
        if name == "split" && args.len() == 2 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::StrSplit { err_slot });
            return Ok((err_slot, ValType::Array(Box::new(ValType::Str))));
        }
        if name == "parse_int" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::StrParseInt { err_slot });
            return Ok((err_slot, ValType::Int));
        }
        if name == "base64_decode" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::Base64Decode { err_slot });
            return Ok((err_slot, ValType::Str));
        }
        if name == "json_parse" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::JsonParse { err_slot });
            return Ok((err_slot, ValType::Json));
        }
        if name == "json_get" && args.len() == 2 {
            self.lower_expr_expect(&args[0], Some(&ValType::Json))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::JsonGet { err_slot });
            return Ok((err_slot, ValType::Json));
        }
        if name == "json_at" && args.len() == 2 {
            self.lower_expr_expect(&args[0], Some(&ValType::Json))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Int))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::JsonAt { err_slot });
            return Ok((err_slot, ValType::Json));
        }
        if name == "json_as_string" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Json))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::JsonAsString { err_slot });
            return Ok((err_slot, ValType::Str));
        }
        if name == "json_as_int" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Json))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::JsonAsInt { err_slot });
            return Ok((err_slot, ValType::Int));
        }
        if name == "json_as_float" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Json))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::JsonAsFloat { err_slot });
            return Ok((err_slot, ValType::Float));
        }
        if name == "json_as_bool" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Json))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::JsonAsBool { err_slot });
            return Ok((err_slot, ValType::Bool));
        }
        if name == "json_set" && args.len() == 3 {
            self.lower_expr_expect(&args[0], Some(&ValType::Json))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
            self.lower_expr_expect(&args[2], Some(&ValType::Json))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::JsonSet { err_slot });
            return Ok((err_slot, ValType::Void));
        }
        if name == "json_push" && args.len() == 2 {
            self.lower_expr_expect(&args[0], Some(&ValType::Json))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Json))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::JsonPush { err_slot });
            return Ok((err_slot, ValType::Void));
        }
        if name == "read_file" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::ReadFile { err_slot });
            return Ok((err_slot, ValType::Str));
        }
        if name == "env" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::Env { err_slot });
            return Ok((err_slot, ValType::Str));
        }
        if name == "list_dir" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::ListDir { err_slot });
            return Ok((err_slot, ValType::Array(Box::new(ValType::Str))));
        }
        if name == "make_dir" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::MakeDir { err_slot });
            return Ok((err_slot, ValType::Void));
        }
        if name == "delete_file" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::DeleteFile { err_slot });
            return Ok((err_slot, ValType::Void));
        }
        if name == "join_timeout" && args.len() == 2 {
            self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Int))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::JoinTimeout { err_slot });
            return Ok((err_slot, ValType::Bool));
        }
        if name == "http_get" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::HttpGet { err_slot });
            return Ok((err_slot, ValType::Str));
        }
        if name == "http_post" && args.len() == 2 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::HttpPost { err_slot });
            return Ok((err_slot, ValType::Str));
        }
        if name == "http_request_headers" && args.len() == 4 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
            self.lower_expr_expect(&args[2], Some(&ValType::Str))?;
            let hdr_ty = ValType::Map(Box::new(ValType::Str), Box::new(ValType::Str));
            self.lower_expr_expect(&args[3], Some(&hdr_ty))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::HttpRequestHeaders { err_slot });
            return Ok((err_slot, ValType::Str));
        }
        if name == "http_stream_open" && args.len() == 3 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
            self.lower_expr_expect(&args[2], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::HttpStreamOpen { err_slot });
            return Ok((err_slot, ValType::Int));
        }
        if name == "http_stream_next" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::HttpStreamNext { err_slot });
            return Ok((err_slot, ValType::Str));
        }
        if name == "http_serve" && args.len() == 3 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
            self.lower_expr_expect(&args[2], Some(&ValType::Int))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::HttpServe { err_slot });
            return Ok((err_slot, ValType::Void));
        }
        if name == "tcp_listen" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::TcpListen { err_slot });
            return Ok((err_slot, ValType::Int));
        }
        if name == "tcp_accept" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::TcpAccept { err_slot });
            return Ok((err_slot, ValType::Int));
        }
        if name == "tcp_read" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::TcpRead { err_slot });
            return Ok((err_slot, ValType::Str));
        }
        if name == "tcp_write" && args.len() == 2 {
            self.lower_expr_expect(&args[0], Some(&ValType::Int))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::TcpWrite { err_slot });
            return Ok((err_slot, ValType::Void));
        }
        if name == "write_file" && args.len() == 2 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::WriteFile { err_slot });
            return Ok((err_slot, ValType::Void));
        }
        if name == "append_file" && args.len() == 2 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            self.lower_expr_expect(&args[1], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::AppendFile { err_slot });
            return Ok((err_slot, ValType::Void));
        }
        if name == "input" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::InputLine { err_slot });
            return Ok((err_slot, ValType::Str));
        }
        if name == "to_int" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Float))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::FloatToInt { err_slot });
            return Ok((err_slot, ValType::Int));
        }
        if name == "parse_float" && args.len() == 1 {
            self.lower_expr_expect(&args[0], Some(&ValType::Str))?;
            let err_slot = self.fresh_slot(ValType::Int);
            self.emit(Instr::StrParseFloat { err_slot });
            return Ok((err_slot, ValType::Float));
        }
        let param_tys = self.func_param_types.get(name).cloned();
        for (i, a) in args.iter().enumerate() {
            let expected_arg = param_tys.as_ref().and_then(|pts| pts.get(i));
            self.lower_expr_expect(a, expected_arg)?;
        }
        let err_slot = self.fresh_slot(ValType::Int);
        self.emit(Instr::CallFallible {
            func: name.clone(),
            nargs: args.len(),
            err_slot,
        });
        let ret = self.func_ret.get(name).cloned().unwrap_or(ValType::Void);
        Ok((err_slot, ret))
    }
}

pub fn lower(program: &AstProgram) -> Result<Program, String> {
    lower_with_file(program, "<input>")
}

pub fn lower_with_file(program: &AstProgram, source_file: &str) -> Result<Program, String> {
    let lowerer = Lowerer::new(source_file);
    lowerer.lower_program(program)
}
