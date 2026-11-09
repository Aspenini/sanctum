//! Cranelift JIT (and later object) backend.

use cranelift_codegen::ir::condcodes::{FloatCC, IntCC};
use cranelift_codegen::ir::immediates::Ieee64;
use cranelift_codegen::ir::{
    AbiParam, Block, InstBuilder, MemFlagsData, Signature, StackSlot, StackSlotData, StackSlotKind,
    Type, Value, types,
};
use cranelift_codegen::settings::{self, Configurable};
use cranelift_frontend::{FunctionBuilder, FunctionBuilderContext, Variable};
#[cfg(target_arch = "x86_64")]
use cranelift_jit::{ArenaMemoryProvider, BranchProtection, JITMemoryKind, JITMemoryProvider};
use cranelift_jit::{JITBuilder, JITModule};
use cranelift_module::{
    DataDescription, DataId, FuncId, Linkage, Module as _, default_libcall_names,
};
use holyc_ast::*;
use holyc_sema::{ClassInfo, FunctionInfo, Sema, resolve_ty};
use std::collections::{HashMap, HashSet};
#[cfg(target_arch = "x86_64")]
use std::io;
use std::mem;
use thiserror::Error;

mod calls;
mod collect;
mod expr;
mod frame;
mod stmt;

use collect::*;

/// Exception code thrown by integer division by zero (`'DivZero'`).
const DIV_ZERO_EXCEPTION: i64 = i64::from_le_bytes(*b"DivZero\0");

#[derive(Debug, Error)]
pub enum CodegenError {
    #[error("{0}")]
    Msg(String),
    #[error("cranelift: {0}")]
    Cranelift(String),
}

impl From<cranelift_module::ModuleError> for CodegenError {
    fn from(e: cranelift_module::ModuleError) -> Self {
        CodegenError::Cranelift(e.to_string())
    }
}

pub struct JitProgram {
    module: JITModule,
    main_id: FuncId,
    function_ids: HashMap<String, FuncId>,
    global_id: DataId,
    globals: HashMap<String, GlobalInfo>,
    finalized: bool,
}

/// Address and storage size of one finalized JIT global.
pub struct JitGlobal {
    pub name: String,
    pub address: *mut u8,
    pub size: usize,
}

#[cfg(target_arch = "x86_64")]
struct BoundedJitMemory {
    arena: ArenaMemoryProvider,
    requested: usize,
    allocations: usize,
    recent: Vec<(usize, u64, &'static str)>,
}

#[cfg(target_arch = "x86_64")]
impl BoundedJitMemory {
    fn new(size: usize) -> Result<Self, CodegenError> {
        let arena = ArenaMemoryProvider::new_with_size(size).map_err(|error| {
            CodegenError::Cranelift(format!("unable to reserve JIT arena: {error}"))
        })?;
        Ok(Self {
            arena,
            requested: 0,
            allocations: 0,
            recent: Vec::new(),
        })
    }
}

#[cfg(target_arch = "x86_64")]
impl JITMemoryProvider for BoundedJitMemory {
    fn allocate(&mut self, size: usize, align: u64, kind: JITMemoryKind) -> io::Result<*mut u8> {
        let kind_name = match kind {
            JITMemoryKind::Executable => "executable",
            JITMemoryKind::Writable => "writable",
            JITMemoryKind::ReadOnly => "read-only",
        };
        self.requested = self.requested.saturating_add(size);
        self.allocations += 1;
        self.recent.push((size, align, kind_name));
        if self.recent.len() > 8 {
            self.recent.remove(0);
        }
        self.arena.allocate(size, align, kind).map_err(|error| {
            io::Error::new(
                error.kind(),
                format!(
                    "{error}; {} bytes requested across {} allocations; recent requests: {:?}",
                    self.requested, self.allocations, self.recent
                ),
            )
        })
    }

    unsafe fn free_memory(&mut self) {
        unsafe { self.arena.free_memory() };
    }

    fn finalize(
        &mut self,
        branch_protection: BranchProtection,
    ) -> cranelift_module::ModuleResult<()> {
        self.arena.finalize(branch_protection)
    }
}

impl JitProgram {
    fn finalize(&mut self) -> Result<(), CodegenError> {
        if self.finalized {
            return Ok(());
        }
        self.module
            .finalize_definitions()
            .map_err(|e| CodegenError::Cranelift(e.to_string()))?;
        self.finalized = true;
        Ok(())
    }

    /// Finalize the module and expose its packed globals to a compatibility
    /// host before the generated entry point starts executing. Returned
    /// addresses remain valid only while this `JitProgram` is alive.
    pub fn global_bindings(&mut self) -> Result<Vec<JitGlobal>, CodegenError> {
        self.finalize()?;
        let (base, allocation_size) = self.module.get_finalized_data(self.global_id);
        let mut bindings = Vec::with_capacity(self.globals.len());
        for (name, global) in &self.globals {
            let offset = usize::try_from(global.offset)
                .map_err(|_| CodegenError::Msg("negative global offset".into()))?;
            let size = usize::try_from(global.ty.size().max(1))
                .map_err(|_| CodegenError::Msg(format!("global `{name}` is too large")))?;
            if offset.saturating_add(size) > allocation_size {
                return Err(CodegenError::Msg(format!(
                    "global `{name}` exceeds its JIT allocation"
                )));
            }
            bindings.push(JitGlobal {
                name: name.clone(),
                address: unsafe { base.add(offset) }.cast_mut(),
                size,
            });
        }
        Ok(bindings)
    }

    pub fn run(&mut self) -> Result<(), CodegenError> {
        self.finalize()?;
        if std::env::var_os("SANCTUM_JIT_MAP").is_some() {
            let mut functions = self
                .function_ids
                .iter()
                .map(|(name, id)| (self.module.get_finalized_function(*id) as usize, name))
                .collect::<Vec<_>>();
            functions.sort_unstable_by_key(|(address, _)| *address);
            for (address, name) in functions {
                eprintln!("JIT {address:#018x} {name}");
            }
        }
        let code = self.module.get_finalized_function(self.main_id);
        let f: extern "C" fn() = unsafe { mem::transmute(code) };
        f();
        Ok(())
    }
}

pub fn compile_jit(
    ast: &Module,
    sema: &Sema,
    symbols: &[(&str, *const u8)],
    binary_resources: &HashMap<(u32, i64), Vec<u8>>,
) -> Result<JitProgram, CodegenError> {
    #[cfg(target_arch = "x86_64")]
    const JIT_ARENA_SIZE: usize = 128 * 1024 * 1024;

    fn collect_global_order(
        stmt: &Stmt,
        globals: &HashMap<String, Ty>,
        ordered: &mut HashSet<String>,
        order: &mut Vec<String>,
    ) {
        match stmt {
            Stmt::Decl(variable) => {
                if globals.contains_key(&variable.name) && ordered.insert(variable.name.clone()) {
                    order.push(variable.name.clone());
                }
            }
            Stmt::Block { stmts, .. } => {
                for stmt in stmts {
                    collect_global_order(stmt, globals, ordered, order);
                }
            }
            _ => {}
        }
    }

    let mut flag_builder = settings::builder();
    flag_builder
        .set("use_colocated_libcalls", "false")
        .map_err(|e| CodegenError::Msg(e.to_string()))?;
    flag_builder
        .set("is_pic", "false")
        .map_err(|e| CodegenError::Msg(e.to_string()))?;
    // Cranelift defaults to no optimization; HolyC game loops are hot.
    flag_builder
        .set("opt_level", "speed")
        .map_err(|e| CodegenError::Msg(e.to_string()))?;
    // The IR verifier is a debugging aid that costs compile time.
    flag_builder
        .set(
            "enable_verifier",
            if cfg!(debug_assertions) {
                "true"
            } else {
                "false"
            },
        )
        .map_err(|e| CodegenError::Msg(e.to_string()))?;
    let isa_builder = cranelift_native::builder().map_err(|e| CodegenError::Msg(e.to_string()))?;
    let isa = isa_builder
        .finish(settings::Flags::new(flag_builder))
        .map_err(|e| CodegenError::Msg(e.to_string()))?;

    let mut builder = JITBuilder::with_isa(isa, default_libcall_names());
    #[cfg(target_arch = "x86_64")]
    builder.memory_provider(Box::new(BoundedJitMemory::new(JIT_ARENA_SIZE)?));
    for (name, ptr) in symbols {
        // JITBuilder::symbol takes a raw pointer to the host function.
        builder.symbol(*name, *ptr);
    }
    let mut module = JITModule::new(builder);

    // Host boot, even if HolyC never names it.
    {
        let sig = module.make_signature();
        let _ = module.declare_function("tos_boot", Linkage::Import, &sig);
        let _ = sig;
    }

    let ptr_ty = module.target_config().pointer_type();
    let mut ctx = module.make_context();
    let mut func_ctx = FunctionBuilderContext::new();

    // Declare builtins + user functions.
    let mut func_ids: HashMap<String, FuncId> = HashMap::new();
    for (name, info) in &sema.functions {
        let sig = make_sig(&mut module, info, ptr_ty);
        let linkage = if info.is_builtin {
            Linkage::Import
        } else {
            Linkage::Local
        };
        let id = module.declare_function(&info.link_name, linkage, &sig)?;
        func_ids.insert(name.clone(), id);
    }
    declare_runtime_helpers(&mut module, &mut func_ids)?;
    let except_hint = module.declare_data("tos_except_hint", Linkage::Import, false, false)?;

    // Data for string literals.
    let mut strings: HashMap<String, DataId> = HashMap::new();
    let mut global_order = Vec::new();
    let mut ordered = HashSet::new();
    for item in &ast.items {
        if let Item::Stmt(stmt) = item {
            collect_global_order(stmt, &sema.globals, &mut ordered, &mut global_order);
        }
    }
    let mut remaining = sema
        .globals
        .keys()
        .filter(|name| !ordered.contains(*name))
        .cloned()
        .collect::<Vec<_>>();
    remaining.sort();
    global_order.extend(remaining);

    // TempleOS module globals share one packed allocation. Besides matching
    // its address/adjacency semantics, this matters to old unchecked HolyC:
    // programs sometimes read just beyond one global array into its neighbor.
    let mut layout = Vec::new();
    let mut global_bytes = 0usize;
    for name in global_order {
        let ty = sema.globals[&name].clone();
        global_bytes = global_bytes
            .checked_add(7)
            .ok_or_else(|| CodegenError::Msg("global data size overflow".into()))?
            & !7;
        let size = usize::try_from(ty.size().max(1))
            .map_err(|_| CodegenError::Msg(format!("global `{name}` is too large")))?;
        layout.push((name, global_bytes, ty));
        global_bytes = global_bytes
            .checked_add(size)
            .ok_or_else(|| CodegenError::Msg("global data size overflow".into()))?;
    }
    if global_bytes > i32::MAX as usize {
        return Err(CodegenError::Msg("global data exceeds 2 GiB".into()));
    }
    let global_id = module.declare_data("module_globals", Linkage::Local, true, false)?;
    let global_image = vec![0u8; global_bytes.max(1)];
    let mut globals = HashMap::new();
    for (name, offset, ty) in layout {
        let offset = i32::try_from(offset)
            .map_err(|_| CodegenError::Msg("global data exceeds 2 GiB".into()))?;
        globals.insert(
            name,
            GlobalInfo {
                id: global_id,
                offset,
                ty,
            },
        );
    }
    let mut global_desc = DataDescription::new();
    global_desc.define(global_image.into_boxed_slice());
    module.define_data(global_id, &global_desc)?;
    let mut bins: HashMap<(u32, i64), DataId> = HashMap::new();
    for ((file, idx), bytes) in binary_resources {
        let id = module.declare_data(&format!("bin_{file}_{idx}"), Linkage::Local, false, false)?;
        let mut desc = DataDescription::new();
        desc.define(bytes.clone().into_boxed_slice());
        module.define_data(id, &desc)?;
        bins.insert((*file, *idx), id);
    }

    let mut fn_defs = Vec::new();
    for item in &ast.items {
        if let Item::Fn(function) = item {
            collect_fn_defs(function, None, &mut fn_defs);
        }
    }
    let mut static_decls = Vec::new();
    for (link, function) in &fn_defs {
        if let Some(body) = &function.body {
            for stmt in body {
                collect_static_decls(stmt, link, &mut static_decls);
            }
        }
    }
    let mut local_statics = HashMap::new();
    for (index, (link, variable)) in static_decls.iter().enumerate() {
        let ty = resolve_ty(&variable.ty, &sema.classes);
        let size = usize::try_from(ty.size().max(1))
            .ok()
            .filter(|size| *size <= i32::MAX as usize)
            .ok_or_else(|| CodegenError::Msg(format!("static `{}` is too large", variable.name)))?;
        let id =
            module.declare_data(&format!("tos_static_{index}"), Linkage::Local, true, false)?;
        let mut desc = DataDescription::new();
        desc.define_zeroinit(size);
        module.define_data(id, &desc)?;
        if local_statics
            .insert((link.clone(), variable.name.clone()), (id, ty))
            .is_some()
        {
            return Err(CodegenError::Msg(format!(
                "duplicate static `{}` in `{link}`",
                variable.name
            )));
        }
    }
    let mut env_layouts = HashMap::new();
    for (link, function) in &fn_defs {
        if let Some(layout) = env_layout_for(link, function, sema) {
            env_layouts.insert(link.clone(), layout);
        }
    }

    // Define user functions, including nested ones.
    for (link, f) in &fn_defs {
        let Some(body) = &f.body else { continue };
        let info = sema
            .functions
            .get(link)
            .or_else(|| sema.functions.get(&f.name))
            .unwrap();
        ctx.func.signature = make_sig(&mut module, info, ptr_ty);
        {
            let mut bcx = FunctionBuilder::new(&mut ctx.func, &mut func_ctx);
            let entry = bcx.create_block();
            bcx.append_block_params_for_function_params(entry);
            bcx.switch_to_block(entry);
            bcx.seal_block(entry);
            // An empty body would otherwise leave the entry block out of the layout.
            bcx.ensure_inserted_block();

            {
                let mut cg = FnCg {
                    module: &mut module,
                    bcx: &mut bcx,
                    ptr_ty,
                    ret_ty: if info.ret.is_void() {
                        None
                    } else {
                        Some(clif_ty(&info.ret, ptr_ty))
                    },
                    func_ids: &func_ids,
                    strings: &mut strings,
                    bins: &bins,
                    vars: HashMap::new(),
                    globals: &globals,
                    local_statics: &local_statics,
                    module_scope: false,
                    break_targets: Vec::new(),
                    catch_targets: Vec::new(),
                    labels: HashMap::new(),
                    current_link: link.clone(),
                    env_slot: None,
                    env_offsets: HashMap::new(),
                    env_pushed: false,
                    env_layouts: &env_layouts,
                    sema,
                    except_hint,
                };
                cg.begin_env()?;
                for (i, (pname, ty)) in info.params.iter().enumerate() {
                    let val = cg.bcx.block_params(entry)[i];
                    cg.define_local(pname.clone(), ty.clone(), val)?;
                }
                if info.variadic {
                    let argc = cg.bcx.block_params(entry)[info.params.len()];
                    let argv = cg.bcx.block_params(entry)[info.params.len() + 1];
                    cg.define_local("argc".into(), Ty::I64, argc)?;
                    cg.define_local("argv".into(), Ty::Ptr(Box::new(Ty::I64)), argv)?;
                }
                cg.import_captures()?;
                cg.prepare_labels(body)?;
                for stmt in body {
                    cg.stmt(stmt)?;
                }
                cg.finish_returns();
                cg.bcx.seal_all_blocks();
            }
            bcx.finalize(module.target_config());
        }
        let id = func_ids
            .get(link)
            .or_else(|| func_ids.get(&f.name))
            .copied()
            .ok_or_else(|| CodegenError::Msg(format!("missing function id for `{link}`")))?;
        module
            .define_function(id, &mut ctx)
            .map_err(|e| CodegenError::Cranelift(format!("{e:?}")))?;
        module.clear_context(&mut ctx);
    }

    // Module main: global statements, then implicit return.
    let main_sig = module.make_signature();
    let main_id = module.declare_function("tos_module_main", Linkage::Export, &main_sig)?;
    ctx.func.signature = main_sig;
    {
        let mut bcx = FunctionBuilder::new(&mut ctx.func, &mut func_ctx);
        let entry = bcx.create_block();
        bcx.switch_to_block(entry);
        bcx.seal_block(entry);
        // An empty body would otherwise leave the entry block out of the layout.
        bcx.ensure_inserted_block();
        {
            let mut cg = FnCg {
                module: &mut module,
                bcx: &mut bcx,
                ptr_ty,
                ret_ty: None,
                func_ids: &func_ids,
                strings: &mut strings,
                bins: &bins,
                vars: HashMap::new(),
                globals: &globals,
                local_statics: &local_statics,
                module_scope: true,
                break_targets: Vec::new(),
                catch_targets: Vec::new(),
                labels: HashMap::new(),
                current_link: String::new(),
                env_slot: None,
                env_offsets: HashMap::new(),
                env_pushed: false,
                env_layouts: &env_layouts,
                sema,
                except_hint,
            };
            cg.initialize_statics(&static_decls)?;
            cg.prepare_module_labels(&ast.items)?;
            for item in &ast.items {
                if let Item::Stmt(s) = item {
                    cg.stmt(s)?;
                }
            }
            cg.finish_returns();
            cg.bcx.seal_all_blocks();
        }
        bcx.finalize(module.target_config());
    }
    module
        .define_function(main_id, &mut ctx)
        .map_err(|e| CodegenError::Cranelift(format!("{e:?}")))?;
    module.clear_context(&mut ctx);

    let function_ids = ast
        .items
        .iter()
        .filter_map(|item| {
            let Item::Fn(function) = item else {
                return None;
            };
            function
                .body
                .as_ref()
                .map(|_| (function.name.clone(), func_ids[&function.name]))
        })
        .collect();
    Ok(JitProgram {
        module,
        main_id,
        function_ids,
        global_id,
        globals,
        finalized: false,
    })
}

fn declare_runtime_helpers(
    module: &mut JITModule,
    func_ids: &mut HashMap<String, FuncId>,
) -> Result<(), CodegenError> {
    let ptr_ty = module.target_config().pointer_type();
    let mut declare =
        |name: &str, params: &[Type], ret: Option<Type>| -> Result<(), CodegenError> {
            let mut sig = module.make_signature();
            for ty in params {
                sig.params.push(AbiParam::new(*ty));
            }
            if let Some(ty) = ret {
                sig.returns.push(AbiParam::new(ty));
            }
            let id = module.declare_function(name, Linkage::Import, &sig)?;
            func_ids.insert(name.to_string(), id);
            Ok(())
        };
    declare("tos_HasExcept", &[], Some(types::I64))?;
    declare("tos_Throw", &[types::I64], None)?;
    declare("tos_ClearExcept", &[], None)?;
    declare("tos_PowI64", &[types::I64, types::I64], Some(types::I64))?;
    declare("tos_PowF64", &[types::F64, types::F64], Some(types::F64))?;
    declare("tos_EnvPush", &[ptr_ty], None)?;
    declare("tos_EnvPop", &[], None)?;
    declare("tos_EnvPeek", &[], Some(ptr_ty))?;
    Ok(())
}

fn make_sig(module: &mut JITModule, info: &FunctionInfo, ptr_ty: Type) -> Signature {
    let mut sig = module.make_signature();
    if info.name == "Print" {
        // fmt*, argc, argv*
        sig.params.push(AbiParam::new(ptr_ty));
        sig.params.push(AbiParam::new(types::I64));
        sig.params.push(AbiParam::new(ptr_ty));
        sig.returns.push(AbiParam::new(types::I64));
        return sig;
    }
    if info.name == "GrPrint" {
        // dc*, x, y, fmt*, argc, argv*
        sig.params.push(AbiParam::new(ptr_ty));
        sig.params.push(AbiParam::new(types::I64));
        sig.params.push(AbiParam::new(types::I64));
        sig.params.push(AbiParam::new(ptr_ty));
        sig.params.push(AbiParam::new(types::I64));
        sig.params.push(AbiParam::new(ptr_ty));
        sig.returns.push(AbiParam::new(types::I64));
        return sig;
    }
    for (_, ty) in &info.params {
        sig.params.push(AbiParam::new(clif_ty(ty, ptr_ty)));
    }
    if info.variadic {
        sig.params.push(AbiParam::new(types::I64));
        sig.params.push(AbiParam::new(ptr_ty));
    }
    if !info.ret.is_void() {
        sig.returns.push(AbiParam::new(clif_ty(&info.ret, ptr_ty)));
    }
    sig
}

fn clif_ty(ty: &Ty, ptr_ty: Type) -> Type {
    match ty {
        Ty::F64 => types::F64,
        Ty::Ptr(_) | Ty::Array(_, _) | Ty::Fun { .. } | Ty::Class { .. } => ptr_ty,
        Ty::U0 | Ty::I0 => types::I64,
        _ => types::I64,
    }
}

// TempleOS selects the higher raw type for an integer expression, while
// deciding unsigned operations from either operand (Compiler/OptLib.HC).
fn numeric_result_ty(lhs: Ty, rhs: Ty) -> Ty {
    fn rank(ty: &Ty) -> u8 {
        match ty {
            Ty::I0 => 0,
            Ty::U0 => 1,
            Ty::I8 => 4,
            Ty::U8 => 5,
            Ty::I16 => 6,
            Ty::U16 => 7,
            Ty::I32 => 8,
            Ty::U32 => 9,
            Ty::I64 => 10,
            Ty::U64 => 11,
            Ty::F64 => 14,
            _ => 0,
        }
    }
    if rank(&lhs) > rank(&rhs) { lhs } else { rhs }
}

fn unsigned_operands(lhs: Option<&Ty>, rhs: Option<&Ty>) -> bool {
    lhs.is_some_and(Ty::is_unsigned) || rhs.is_some_and(Ty::is_unsigned)
}

fn mem_clif(ty: &Ty) -> Type {
    match ty {
        Ty::F64 => types::F64,
        Ty::I8 | Ty::U8 => types::I8,
        Ty::I16 | Ty::U16 => types::I16,
        Ty::I32 | Ty::U32 => types::I32,
        _ => types::I64,
    }
}

fn scalar_lane_view(ty: &Ty, name: &str) -> Option<Ty> {
    if !ty.is_int() {
        return None;
    }
    let elem = match name {
        "i8" => Ty::I8,
        "u8" => Ty::U8,
        "i16" => Ty::I16,
        "u16" => Ty::U16,
        "i32" => Ty::I32,
        "u32" => Ty::U32,
        "i64" => Ty::I64,
        "u64" => Ty::U64,
        _ => return None,
    };
    Some(Ty::Array(
        Box::new(elem.clone()),
        Some(ty.size().max(8) / elem.size()),
    ))
}

struct FnCg<'a, 'b> {
    module: &'a mut JITModule,
    bcx: &'a mut FunctionBuilder<'b>,
    ptr_ty: Type,
    ret_ty: Option<Type>,
    func_ids: &'a HashMap<String, FuncId>,
    strings: &'a mut HashMap<String, DataId>,
    bins: &'a HashMap<(u32, i64), DataId>,
    vars: HashMap<String, (LocalStorage, Ty)>,
    globals: &'a HashMap<String, GlobalInfo>,
    local_statics: &'a HashMap<(String, String), (DataId, Ty)>,
    module_scope: bool,
    break_targets: Vec<Block>,
    catch_targets: Vec<Block>,
    labels: HashMap<String, Block>,
    current_link: String,
    env_slot: Option<StackSlot>,
    env_offsets: HashMap<String, i32>,
    env_pushed: bool,
    env_layouts: &'a HashMap<String, EnvLayout>,
    sema: &'a Sema,
    /// Host counter that is non-zero while any exception may be pending.
    except_hint: DataId,
}

#[derive(Clone)]
struct GlobalInfo {
    id: DataId,
    offset: i32,
    ty: Ty,
}

#[derive(Clone, Copy)]
enum LocalStorage {
    Value(Variable),
    Stack(StackSlot),
    Static(DataId),
    Env(i32),
    Captured { depth: u32, offset: i32 },
}

struct EnvLayout {
    slots: HashMap<String, (i32, Ty)>,
    size: u32,
}
