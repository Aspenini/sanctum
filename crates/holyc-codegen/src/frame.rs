//! Per-function state: labels, statics, nested-function environments, places and memory.

use super::*;

impl FnCg<'_, '_> {
    pub(crate) fn import_statics(&mut self, link: &str) {
        for ((owner, name), (id, ty)) in self.local_statics {
            if owner == link {
                self.vars
                    .entry(name.clone())
                    .or_insert((LocalStorage::Static(*id), ty.clone()));
            }
        }
    }

    pub(crate) fn initialize_statics(
        &mut self,
        declarations: &[(String, &VarDecl)],
    ) -> Result<(), CodegenError> {
        if !declarations
            .iter()
            .any(|(_, variable)| variable.init.is_some())
        {
            return Ok(());
        }
        // Initialize before module statements, once for the lifetime of this
        // JIT module. Declarations inside loops/branches never reinitialize.
        let id =
            self.module
                .declare_data("tos_statics_initialized", Linkage::Local, true, false)?;
        let mut desc = DataDescription::new();
        desc.define_zeroinit(1);
        self.module.define_data(id, &desc)?;
        let global = self.module.declare_data_in_func(id, self.bcx.func);
        let flag = self.bcx.ins().symbol_value(self.ptr_ty, global);
        let initialized = self
            .bcx
            .ins()
            .load(types::I8, MemFlagsData::trusted(), flag, 0);
        let init_block = self.bcx.create_block();
        let ready = self.bcx.create_block();
        self.bcx
            .ins()
            .brif(initialized, ready, &[], init_block, &[]);
        self.bcx.switch_to_block(init_block);
        self.bcx.seal_block(init_block);
        for (link, variable) in declarations {
            let Some(init) = &variable.init else { continue };
            self.current_link = link.clone();
            self.vars.clear();
            let mut scope = Some(link.clone());
            while let Some(owner) = scope {
                self.import_statics(&owner);
                scope = self
                    .sema
                    .functions
                    .get(&owner)
                    .and_then(|info| info.parent_link.clone());
            }
            let (id, ty) = self.local_statics[&(link.clone(), variable.name.clone())].clone();
            let global = self.module.declare_data_in_func(id, self.bcx.func);
            let ptr = self.bcx.ins().symbol_value(self.ptr_ty, global);
            self.initialize(ptr, &ty, init)?;
        }
        self.current_link.clear();
        self.vars.clear();
        let one = self.bcx.ins().iconst(types::I8, 1);
        self.bcx.ins().store(MemFlagsData::trusted(), one, flag, 0);
        self.bcx.ins().jump(ready, &[]);
        self.bcx.switch_to_block(ready);
        self.bcx.seal_block(ready);
        Ok(())
    }

    pub(crate) fn prepare_labels(&mut self, stmts: &[Stmt]) -> Result<(), CodegenError> {
        let mut names = Vec::new();
        for stmt in stmts {
            gather_labels(stmt, &mut names);
        }
        self.define_labels(names)
    }

    pub(crate) fn prepare_module_labels(&mut self, items: &[Item]) -> Result<(), CodegenError> {
        let mut names = Vec::new();
        for item in items {
            if let Item::Stmt(stmt) = item {
                gather_labels(stmt, &mut names);
            }
        }
        self.define_labels(names)
    }

    pub(crate) fn define_labels(&mut self, names: Vec<String>) -> Result<(), CodegenError> {
        let mut seen = HashSet::new();
        for name in names {
            if !seen.insert(name.clone()) {
                return Err(CodegenError::Msg(format!("duplicate label `{name}`")));
            }
            let block = self.bcx.create_block();
            self.labels.insert(name, block);
        }
        Ok(())
    }

    pub(crate) fn lookup_fn(&self, name: &str) -> Option<&FunctionInfo> {
        self.sema.lookup_function_from(name, &self.current_link)
    }

    pub(crate) fn func_id(&self, name: &str) -> Result<FuncId, CodegenError> {
        let info = self
            .lookup_fn(name)
            .ok_or_else(|| CodegenError::Msg(format!("unknown function `{name}`")))?;
        self.func_ids
            .get(&info.link_name)
            .or_else(|| self.func_ids.get(&info.name))
            .copied()
            .ok_or_else(|| CodegenError::Msg(format!("missing function id for `{name}`")))
    }

    pub(crate) fn begin_env(&mut self) -> Result<(), CodegenError> {
        let Some((size, offsets)) = self.env_layouts.get(&self.current_link).map(|layout| {
            (
                layout.size,
                layout
                    .slots
                    .iter()
                    .map(|(name, (offset, _))| (name.clone(), *offset))
                    .collect::<HashMap<_, _>>(),
            )
        }) else {
            return Ok(());
        };
        let slot = self.bcx.create_sized_stack_slot(StackSlotData::new(
            StackSlotKind::ExplicitSlot,
            size,
            3,
        ));
        let ptr = self.bcx.ins().stack_addr(self.ptr_ty, slot, 0);
        self.memset(ptr, 0, i64::from(size))?;
        self.env_offsets = offsets;
        self.env_slot = Some(slot);
        self.env_pushed = true;
        let _ = self.call_import("tos_EnvPush", &[ptr])?;
        Ok(())
    }

    pub(crate) fn import_captures(&mut self) -> Result<(), CodegenError> {
        let mut depth = u32::from(self.env_pushed);
        let mut parent = self
            .sema
            .functions
            .get(&self.current_link)
            .and_then(|info| info.parent_link.clone());
        while let Some(link) = parent {
            self.import_statics(&link);
            let captured = self.env_layouts.get(&link).map(|layout| {
                layout
                    .slots
                    .iter()
                    .map(|(name, (offset, ty))| (name.clone(), *offset, ty.clone()))
                    .collect::<Vec<_>>()
            });
            if let Some(captured) = captured {
                for (name, offset, ty) in captured {
                    self.vars
                        .entry(name)
                        .or_insert((LocalStorage::Captured { depth, offset }, ty));
                }
            }
            parent = self
                .sema
                .functions
                .get(&link)
                .and_then(|info| info.parent_link.clone());
            depth += 1;
        }
        Ok(())
    }

    pub(crate) fn own_env_ptr(&mut self) -> Result<Value, CodegenError> {
        let slot = self
            .env_slot
            .ok_or_else(|| CodegenError::Msg("function environment is missing".into()))?;
        Ok(self.bcx.ins().stack_addr(self.ptr_ty, slot, 0))
    }

    pub(crate) fn env_at(&mut self, depth: u32) -> Result<Value, CodegenError> {
        let results = self.call_import("tos_EnvPeek", &[])?;
        let mut ptr = results[0];
        for _ in 0..depth {
            ptr = self
                .bcx
                .ins()
                .load(self.ptr_ty, MemFlagsData::trusted(), ptr, 0);
        }
        Ok(ptr)
    }

    pub(crate) fn pop_env(&mut self) -> Result<(), CodegenError> {
        if self.env_pushed && !self.bcx.is_unreachable() {
            let _ = self.call_import("tos_EnvPop", &[])?;
        }
        Ok(())
    }

    pub(crate) fn define_local(
        &mut self,
        name: String,
        ty: Ty,
        val: Value,
    ) -> Result<(), CodegenError> {
        if let Some(offset) = self.env_offsets.get(&name).copied() {
            let env = self.own_env_ptr()?;
            self.store_mem(env, offset, &ty, val)?;
            self.vars.insert(name, (LocalStorage::Env(offset), ty));
            return Ok(());
        }
        let storage = if ty.is_aggregate() {
            let var = self.bcx.declare_var(self.ptr_ty);
            self.bcx.def_var(var, val);
            LocalStorage::Value(var)
        } else {
            let slot = self.bcx.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                ty.size().max(8) as u32,
                3,
            ));
            let ptr = self.bcx.ins().stack_addr(self.ptr_ty, slot, 0);
            self.store_mem(ptr, 0, &ty, val)?;
            LocalStorage::Stack(slot)
        };
        self.vars.insert(name, (storage, ty));
        Ok(())
    }

    pub(crate) fn field_loc(&mut self, expr: &Expr) -> Result<(Value, Ty, i32), CodegenError> {
        let ExprKind::Field { base, name, .. } = &expr.kind else {
            return Err(CodegenError::Msg("not a field".into()));
        };
        let bt = self
            .expr_ty(base)
            .ok_or_else(|| CodegenError::Msg(format!("cannot type field base for `{name}`")))?;
        if let Some(view) = scalar_lane_view(&bt, name) {
            let (ptr, _, off) = self.place(base)?;
            return Ok((ptr, view, off));
        }
        let cname = bt
            .class_name()
            .ok_or_else(|| CodegenError::Msg(format!("`{name}` on non-class")))?
            .to_string();
        let member = self
            .sema
            .classes
            .get(&cname)
            .and_then(|c| c.member(name))
            .ok_or_else(|| CodegenError::Msg(format!("no member `{name}` on {cname}")))?;
        let ty = member.ty.clone();
        let off = member.offset as i32;
        let ptr = self.expr(base)?;
        Ok((ptr, ty, off))
    }

    pub(crate) fn place(&mut self, expr: &Expr) -> Result<(Value, Ty, i32), CodegenError> {
        match &expr.kind {
            ExprKind::Ident(name) => {
                if let Some((storage, ty)) = self.vars.get(name).cloned() {
                    let ptr = match storage {
                        LocalStorage::Value(var) if ty.is_aggregate() => self.bcx.use_var(var),
                        LocalStorage::Stack(slot) => {
                            self.bcx.ins().stack_addr(self.ptr_ty, slot, 0)
                        }
                        LocalStorage::Static(id) => {
                            let global = self.module.declare_data_in_func(id, self.bcx.func);
                            self.bcx.ins().symbol_value(self.ptr_ty, global)
                        }
                        LocalStorage::Env(offset) => {
                            let env = self.own_env_ptr()?;
                            self.place_addr(env, offset)
                        }
                        LocalStorage::Captured { depth, offset } => {
                            let env = self.env_at(depth)?;
                            self.place_addr(env, offset)
                        }
                        LocalStorage::Value(_) => {
                            return Err(CodegenError::Msg(format!(
                                "local `{name}` is not addressable"
                            )));
                        }
                    };
                    return Ok((ptr, ty, 0));
                }
                if let Some(info) = self.globals.get(name).cloned() {
                    let global = self.module.declare_data_in_func(info.id, self.bcx.func);
                    let ptr = self.bcx.ins().symbol_value(self.ptr_ty, global);
                    return Ok((ptr, info.ty, info.offset));
                }
                Err(CodegenError::Msg(format!("unknown variable `{name}`")))
            }
            ExprKind::Field { .. } => self.field_loc(expr),
            ExprKind::Deref(inner) => {
                let ty = match self.expr_ty(inner) {
                    Some(Ty::Ptr(ty)) => *ty,
                    other => {
                        return Err(CodegenError::Msg(format!(
                            "cannot dereference non-pointer expression {:?} (type {other:?})",
                            inner.kind
                        )));
                    }
                };
                Ok((self.expr(inner)?, ty, 0))
            }
            ExprKind::Index { base, index } => {
                let elem = match self.expr_ty(base) {
                    Some(Ty::Array(elem, _)) | Some(Ty::Ptr(elem)) => *elem,
                    other => {
                        return Err(CodegenError::Msg(format!(
                            "cannot index expression {:?} with type {other:?}",
                            base.kind
                        )));
                    }
                };
                let base_ptr = self.expr(base)?;
                let index = self.expr(index)?;
                let byte_offset = self.bcx.ins().imul_imm_s(index, elem.size());
                let ptr = self.bcx.ins().iadd(base_ptr, byte_offset);
                Ok((ptr, elem, 0))
            }
            _ => Err(CodegenError::Msg(
                "expression is not an addressable place".into(),
            )),
        }
    }

    pub(crate) fn place_addr(&mut self, ptr: Value, off: i32) -> Value {
        if off == 0 {
            ptr
        } else {
            let off = self.bcx.ins().iconst(self.ptr_ty, i64::from(off));
            self.bcx.ins().iadd(ptr, off)
        }
    }

    pub(crate) fn read_place(
        &mut self,
        ptr: Value,
        ty: &Ty,
        off: i32,
    ) -> Result<Value, CodegenError> {
        if ty.is_aggregate() {
            Ok(self.place_addr(ptr, off))
        } else {
            self.load_mem(ptr, off, ty)
        }
    }

    pub(crate) fn write_place(
        &mut self,
        ptr: Value,
        ty: &Ty,
        off: i32,
        val: Value,
    ) -> Result<(), CodegenError> {
        if ty.is_aggregate() {
            let dst = self.place_addr(ptr, off);
            self.memcpy(dst, val, ty.size())
        } else {
            self.store_mem(ptr, off, ty, val)
        }
    }

    pub(crate) fn initialize(
        &mut self,
        dst: Value,
        ty: &Ty,
        init: &Expr,
    ) -> Result<(), CodegenError> {
        match (ty, &init.kind) {
            (Ty::Array(elem, count), ExprKind::InitList(values)) => {
                let limit = count.map_or(values.len(), |n| n.max(0) as usize);
                for (index, value) in values.iter().take(limit).enumerate() {
                    let offset = elem.size().checked_mul(index as i64).ok_or_else(|| {
                        CodegenError::Msg("array initializer offset overflow".into())
                    })?;
                    let offset = i32::try_from(offset)
                        .map_err(|_| CodegenError::Msg("array initializer is too large".into()))?;
                    let item_dst = self.place_addr(dst, offset);
                    self.initialize(item_dst, elem, value)?;
                }
                Ok(())
            }
            (Ty::Class { name, .. }, ExprKind::InitList(values)) => {
                let members = self
                    .sema
                    .classes
                    .get(name)
                    .map(|class| class.members.clone())
                    .ok_or_else(|| CodegenError::Msg(format!("unknown class `{name}`")))?;
                for (member, value) in members.iter().zip(values) {
                    let offset = i32::try_from(member.offset)
                        .map_err(|_| CodegenError::Msg("class initializer is too large".into()))?;
                    let member_dst = self.place_addr(dst, offset);
                    self.initialize(member_dst, &member.ty, value)?;
                }
                Ok(())
            }
            (_, ExprKind::InitList(values)) => {
                if let Some(value) = values.first() {
                    self.initialize(dst, ty, value)
                } else {
                    Ok(())
                }
            }
            _ if ty.is_aggregate() => {
                let src = self.expr(init)?;
                self.memcpy(dst, src, ty.size())
            }
            _ => {
                let value = self.expr(init)?;
                self.store_mem(dst, 0, ty, value)
            }
        }
    }

    pub(crate) fn load_mem(
        &mut self,
        ptr: Value,
        off: i32,
        ty: &Ty,
    ) -> Result<Value, CodegenError> {
        let mt = mem_clif(ty);
        let v = self.bcx.ins().load(mt, MemFlagsData::trusted(), ptr, off);
        if mt == types::I64 || mt == types::F64 {
            Ok(v)
        } else if ty.is_unsigned() {
            Ok(self.bcx.ins().uextend(types::I64, v))
        } else {
            Ok(self.bcx.ins().sextend(types::I64, v))
        }
    }

    pub(crate) fn store_mem(
        &mut self,
        ptr: Value,
        off: i32,
        ty: &Ty,
        val: Value,
    ) -> Result<(), CodegenError> {
        let mt = mem_clif(ty);
        let val = if mt == types::F64 || self.value_ty(val) == types::F64 {
            self.coerce_to(val, mt)
        } else {
            val
        };
        let v = if mt == types::I64 || mt == types::F64 {
            val
        } else {
            self.bcx.ins().ireduce(mt, val)
        };
        self.bcx.ins().store(MemFlagsData::trusted(), v, ptr, off);
        Ok(())
    }

    pub(crate) fn memset(&mut self, ptr: Value, val: i64, n: i64) -> Result<(), CodegenError> {
        let id = *self
            .func_ids
            .get("MemSet")
            .ok_or_else(|| CodegenError::Msg("MemSet missing".into()))?;
        let v = self.bcx.ins().iconst(types::I64, val);
        let nv = self.bcx.ins().iconst(types::I64, n);
        self.call_function(id, &[ptr, v, nv]);
        self.after_call()?;
        Ok(())
    }

    pub(crate) fn memcpy(&mut self, dst: Value, src: Value, n: i64) -> Result<(), CodegenError> {
        let id = *self
            .func_ids
            .get("MemCpy")
            .ok_or_else(|| CodegenError::Msg("MemCpy missing".into()))?;
        let nv = self.bcx.ins().iconst(types::I64, n);
        self.call_function(id, &[dst, src, nv]);
        self.after_call()?;
        Ok(())
    }

    pub(crate) fn finish_returns(&mut self) {
        if self.bcx.is_unreachable() {
            return;
        }
        let _ = self.pop_env();
        match self.ret_ty {
            None => {
                self.bcx.ins().return_(&[]);
            }
            Some(ty) => {
                let z = self.zero(ty);
                self.bcx.ins().return_(&[z]);
            }
        }
    }
}
