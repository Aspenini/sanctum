//! Calls into HolyC and the host, exception checks after calls, default and variadic arguments.

use super::*;

impl FnCg<'_, '_> {
    pub(crate) fn call_import(
        &mut self,
        name: &str,
        args: &[Value],
    ) -> Result<Vec<Value>, CodegenError> {
        let id = *self
            .func_ids
            .get(name)
            .ok_or_else(|| CodegenError::Msg(format!("missing runtime helper `{name}`")))?;
        Ok(self.call_function(id, args))
    }

    /// Emit calls through an absolute function address.
    ///
    /// Cranelift's x86 direct-call relocation is limited to a signed 32-bit
    /// displacement. Windows ASLR can place host functions or separately
    /// allocated JIT functions more than 2 GiB apart, so neither imported nor
    /// HolyC-to-HolyC calls may rely on that relocation.
    pub(crate) fn call_function(&mut self, id: FuncId, args: &[Value]) -> Vec<Value> {
        let signature = self
            .module
            .declarations()
            .get_function_decl(id)
            .signature
            .clone();
        let function = self.module.declare_func_in_func(id, self.bcx.func);
        let address = self.bcx.ins().func_addr(self.ptr_ty, function);
        let signature = self.bcx.import_signature(signature);
        let call = self.bcx.ins().call_indirect(signature, address, args);
        self.bcx.inst_results(call).to_vec()
    }

    pub(crate) fn emit_unwind_return(&mut self) {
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

    pub(crate) fn after_call(&mut self) -> Result<(), CodegenError> {
        if self.bcx.is_unreachable() {
            return Ok(());
        }
        // Fast path: one load of the host's exception hint. Only when it is
        // non-zero does the exact per-thread `tos_HasExcept` check run.
        let hint_gv = self
            .module
            .declare_data_in_func(self.except_hint, self.bcx.func);
        let hint_addr = self.bcx.ins().symbol_value(self.ptr_ty, hint_gv);
        let hint = self
            .bcx
            .ins()
            .load(self.ptr_ty, MemFlagsData::new(), hint_addr, 0);
        let slow = self.bcx.create_block();
        let cont = self.bcx.create_block();
        self.bcx.set_cold_block(slow);
        self.bcx.ins().brif(hint, slow, &[], cont, &[]);
        self.bcx.switch_to_block(slow);
        self.bcx.seal_block(slow);
        let has = self.call_import("tos_HasExcept", &[])?;
        let cond = self.truthy(has[0])?;
        if let Some(catch) = self.catch_targets.last().copied() {
            self.bcx.ins().brif(cond, catch, &[], cont, &[]);
        } else {
            let unwind = self.bcx.create_block();
            self.bcx.ins().brif(cond, unwind, &[], cont, &[]);
            self.bcx.switch_to_block(unwind);
            self.bcx.seal_block(unwind);
            self.emit_unwind_return();
        }
        self.bcx.switch_to_block(cont);
        self.bcx.seal_block(cont);
        Ok(())
    }

    pub(crate) fn callee_function<'c>(&'c self, callee: &'c Expr) -> Option<&'c FunctionInfo> {
        let mut expr = callee;
        if let ExprKind::Deref(inner) = &expr.kind {
            expr = inner;
        }
        if let ExprKind::Addr(inner) = &expr.kind {
            expr = inner;
        }
        match &expr.kind {
            ExprKind::Ident(name) => self.lookup_fn(name),
            _ => None,
        }
    }

    pub(crate) fn call(
        &mut self,
        callee: &Expr,
        args: &[Option<Expr>],
    ) -> Result<Value, CodegenError> {
        let ExprKind::Ident(name) = &callee.kind else {
            let address = if let ExprKind::Deref(inner) = &callee.kind {
                self.expr(inner)?
            } else {
                self.expr(callee)?
            };
            let info = self.callee_function(callee).cloned();
            let (signature, values) = if let Some(info) = &info {
                let signature = make_sig(self.module, info, self.ptr_ty);
                (signature, self.call_arguments(info, args)?)
            } else {
                // Unprototyped callbacks retain the inferred fixed-argument
                // signature used by TempleOS draw/transform callbacks.
                let mut signature = self.module.make_signature();
                let mut values = Vec::new();
                for arg in args {
                    let value = match arg {
                        Some(expr) => self.expr(expr)?,
                        None => self.bcx.ins().iconst(types::I64, 0),
                    };
                    signature.params.push(AbiParam::new(self.value_ty(value)));
                    values.push(value);
                }
                (signature, values)
            };
            let signature = self.bcx.import_signature(signature);
            let call = self.bcx.ins().call_indirect(signature, address, &values);
            let results = self.bcx.inst_results(call);
            let value = if results.is_empty() {
                self.bcx.ins().iconst(types::I64, 0)
            } else {
                results[0]
            };
            self.after_call()?;
            return Ok(value);
        };
        let id = self.func_id(name)?;
        let info = self
            .lookup_fn(name)
            .cloned()
            .ok_or_else(|| CodegenError::Msg(format!("unknown function `{name}`")))?;
        let vals = self.call_arguments(&info, args)?;
        let results = self.call_function(id, &vals);
        let value = if results.is_empty() {
            self.bcx.ins().iconst(types::I64, 0)
        } else {
            results[0]
        };
        self.after_call()?;
        Ok(value)
    }

    pub(crate) fn call_arguments(
        &mut self,
        info: &FunctionInfo,
        args: &[Option<Expr>],
    ) -> Result<Vec<Value>, CodegenError> {
        if info.is_builtin
            && info.name == "Print"
            && args.first().and_then(Option::as_ref).is_none()
        {
            return Err(CodegenError::Msg("Print needs a format".into()));
        }
        let mut values = Vec::new();
        for (index, (_, ty)) in info.params.iter().enumerate() {
            let supplied = args.get(index).and_then(Option::as_ref);
            let default = info.defaults.get(index).and_then(Option::as_ref);
            let value = match supplied.or(default) {
                Some(expr) => {
                    let raw = self.expr(expr)?;
                    self.coerce_to(raw, clif_ty(ty, self.ptr_ty))
                }
                // As in HolyC, an omitted argument without a default is zero.
                None => self.zero(clif_ty(ty, self.ptr_ty)),
            };
            values.push(value);
        }
        if info.variadic {
            let extras = args.get(info.params.len()..).unwrap_or_default();
            let (argc, argv) = self.pack_variadic(extras)?;
            values.push(argc);
            values.push(argv);
        }
        Ok(values)
    }

    pub(crate) fn pack_variadic(
        &mut self,
        args: &[Option<Expr>],
    ) -> Result<(Value, Value), CodegenError> {
        let argc = self.bcx.ins().iconst(types::I64, args.len() as i64);
        let argv = if args.is_empty() {
            self.bcx.ins().iconst(self.ptr_ty, 0)
        } else {
            let size = args
                .len()
                .checked_mul(8)
                .and_then(|size| u32::try_from(size).ok())
                .filter(|size| *size <= i32::MAX as u32)
                .ok_or_else(|| CodegenError::Msg("too many variadic arguments".into()))?;
            let slot = self.bcx.create_sized_stack_slot(StackSlotData::new(
                StackSlotKind::ExplicitSlot,
                size,
                3,
            ));
            for (i, arg) in args.iter().enumerate() {
                let value = match arg {
                    Some(expr) => self.expr(expr)?,
                    None => self.bcx.ins().iconst(types::I64, 0),
                };
                // argv consists of raw 64-bit slots, including F64 bit patterns.
                let value = self.bitcast_or_coerce(value, types::I64);
                self.bcx
                    .ins()
                    .stack_store(self.ptr_ty, value, slot, (i * 8) as i32);
            }
            self.bcx.ins().stack_addr(self.ptr_ty, slot, 0)
        };
        Ok((argc, argv))
    }
}
