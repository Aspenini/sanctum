//! Expression lowering: values, coercions, operators and assignment.

use super::*;

impl FnCg<'_, '_> {
    /// Integer division or remainder without hardware traps.
    ///
    /// A zero divisor throws the HolyC exception `'DivZero'` instead of
    /// killing the process (on Android the runner shares the app process),
    /// and signed `MIN / -1` wraps instead of faulting.
    pub(crate) fn int_div(
        &mut self,
        l: Value,
        r: Value,
        unsigned: bool,
        remainder: bool,
    ) -> Result<Value, CodegenError> {
        let ty = self.bcx.func.dfg.value_type(r);
        let is_zero = self.bcx.ins().icmp_imm_s(IntCC::Equal, r, 0);
        let throw_block = self.bcx.create_block();
        let cont = self.bcx.create_block();
        self.bcx.set_cold_block(throw_block);
        self.bcx.ins().brif(is_zero, throw_block, &[], cont, &[]);
        self.bcx.switch_to_block(throw_block);
        self.bcx.seal_block(throw_block);
        let code = self.bcx.ins().iconst(types::I64, DIV_ZERO_EXCEPTION);
        self.call_import("tos_Throw", &[code])?;
        if let Some(catch) = self.catch_targets.last().copied() {
            self.bcx.ins().jump(catch, &[]);
        } else {
            self.emit_unwind_return();
        }
        self.bcx.switch_to_block(cont);
        self.bcx.seal_block(cont);
        if unsigned {
            return Ok(if remainder {
                self.bcx.ins().urem(l, r)
            } else {
                self.bcx.ins().udiv(l, r)
            });
        }
        let minus_one = self.bcx.ins().icmp_imm_s(IntCC::Equal, r, -1);
        let one = self.bcx.ins().iconst(ty, 1);
        let safe = self.bcx.ins().select(minus_one, one, r);
        Ok(if remainder {
            let value = self.bcx.ins().srem(l, safe);
            let zero = self.bcx.ins().iconst(ty, 0);
            self.bcx.ins().select(minus_one, zero, value)
        } else {
            let value = self.bcx.ins().sdiv(l, safe);
            let negated = self.bcx.ins().ineg(l);
            self.bcx.ins().select(minus_one, negated, value)
        })
    }

    pub(crate) fn expr_ty(&self, e: &Expr) -> Option<Ty> {
        match &e.kind {
            ExprKind::Call { callee, .. } => self.callee_function(callee).map(|f| f.ret.clone()),
            ExprKind::Ident(n) => self
                .vars
                .get(n)
                .map(|(_, t)| t.clone())
                .or_else(|| self.globals.get(n).map(|global| global.ty.clone()))
                .or_else(|| self.lookup_fn(n).map(|f| f.ret.clone())),
            ExprKind::Field { base, name, .. } => {
                let bt = self.expr_ty(base)?;
                if let Some(view) = scalar_lane_view(&bt, name) {
                    return Some(view);
                }
                let cname = bt.class_name()?;
                self.sema
                    .classes
                    .get(cname)?
                    .member(name)
                    .map(|m| m.ty.clone())
            }
            ExprKind::Addr(inner) => Some(Ty::Ptr(Box::new(self.expr_ty(inner)?))),
            ExprKind::Deref(inner) => match self.expr_ty(inner)? {
                Ty::Ptr(t) => Some(*t),
                _ => None,
            },
            ExprKind::Index { base, .. } => match self.expr_ty(base)? {
                Ty::Array(elem, _) | Ty::Ptr(elem) => Some(*elem),
                _ => None,
            },
            ExprKind::Int(_) | ExprKind::Char(_) => Some(Ty::I64),
            ExprKind::Float(_) => Some(Ty::F64),
            ExprKind::Str(_) => Some(Ty::Ptr(Box::new(Ty::U8))),
            ExprKind::Unary { op: UnOp::Not, .. } => Some(Ty::I64),
            ExprKind::Unary { expr, .. } => self.expr_ty(expr),
            ExprKind::Binary { op, lhs, rhs } => {
                if op.is_assign() {
                    self.expr_ty(lhs)
                } else if op.is_cmp() || matches!(op, BinOp::And | BinOp::Or | BinOp::XorBool) {
                    Some(Ty::I64)
                } else if matches!(op, BinOp::Add | BinOp::Sub)
                    && matches!(self.expr_ty(lhs), Some(Ty::Ptr(_)))
                {
                    self.expr_ty(lhs)
                } else if op == &BinOp::Add && matches!(self.expr_ty(rhs), Some(Ty::Ptr(_))) {
                    self.expr_ty(rhs)
                } else {
                    Some(numeric_result_ty(self.expr_ty(lhs)?, self.expr_ty(rhs)?))
                }
            }
            ExprKind::ChainCmp { .. } => Some(Ty::I64),
            ExprKind::Sequence(exprs) => exprs.last().and_then(|expr| self.expr_ty(expr)),
            ExprKind::Cast { ty, .. } => Some(resolve_ty(ty, &self.sema.classes)),
            _ => None,
        }
    }

    pub(crate) fn value_ty(&self, value: Value) -> Type {
        self.bcx.func.dfg.value_type(value)
    }

    pub(crate) fn coerce_to(&mut self, value: Value, target: Type) -> Value {
        let source = self.value_ty(value);
        if source == target {
            value
        } else if target == types::F64 {
            self.bcx.ins().fcvt_from_sint(types::F64, value)
        } else if source == types::F64 {
            self.bcx.ins().fcvt_to_sint_sat(target, value)
        } else {
            value
        }
    }

    pub(crate) fn bitcast_or_coerce(&mut self, value: Value, target: Type) -> Value {
        let source = self.value_ty(value);
        if source == target {
            value
        } else if source == types::F64 && target == types::I64 {
            self.bcx
                .ins()
                .bitcast(types::I64, MemFlagsData::new(), value)
        } else if source == types::I64 && target == types::F64 {
            self.bcx
                .ins()
                .bitcast(types::F64, MemFlagsData::new(), value)
        } else {
            self.coerce_to(value, target)
        }
    }

    pub(crate) fn promote_numeric(&mut self, lhs: Value, rhs: Value) -> (Value, Value, bool) {
        let float = self.value_ty(lhs) == types::F64 || self.value_ty(rhs) == types::F64;
        if float {
            (
                self.coerce_to(lhs, types::F64),
                self.coerce_to(rhs, types::F64),
                true,
            )
        } else {
            (lhs, rhs, false)
        }
    }

    pub(crate) fn truthy(&mut self, v: Value) -> Result<Value, CodegenError> {
        if self.value_ty(v) == types::F64 {
            let zero = self.bcx.ins().f64const(Ieee64::with_float(0.0));
            Ok(self.bcx.ins().fcmp(FloatCC::NotEqual, v, zero))
        } else {
            Ok(self.bcx.ins().icmp_imm_s(IntCC::NotEqual, v, 0))
        }
    }

    pub(crate) fn zero(&mut self, ty: Type) -> Value {
        if ty == types::F64 {
            self.bcx.ins().f64const(Ieee64::with_float(0.0))
        } else {
            self.bcx.ins().iconst(ty, 0)
        }
    }

    pub(crate) fn intern_str(&mut self, s: &str) -> Result<Value, CodegenError> {
        let id = if let Some(id) = self.strings.get(s) {
            *id
        } else {
            let mut bytes = s.as_bytes().to_vec();
            bytes.push(0);
            let name = format!("str{}", self.strings.len());
            let id = self
                .module
                .declare_data(&name, Linkage::Local, false, false)?;
            let mut desc = DataDescription::new();
            desc.define(bytes.into_boxed_slice());
            self.module.define_data(id, &desc)?;
            self.strings.insert(s.to_string(), id);
            id
        };
        let gv = self.module.declare_data_in_func(id, self.bcx.func);
        Ok(self.bcx.ins().symbol_value(self.ptr_ty, gv))
    }

    pub(crate) fn expr(&mut self, expr: &Expr) -> Result<Value, CodegenError> {
        match &expr.kind {
            ExprKind::Int(v) => Ok(self.bcx.ins().iconst(types::I64, *v)),
            ExprKind::Char(v) => Ok(self.bcx.ins().iconst(types::I64, *v)),
            ExprKind::Float(v) => Ok(self.bcx.ins().f64const(Ieee64::with_float(*v))),
            ExprKind::Str(s) => self.intern_str(s),
            ExprKind::InitList(_) => Err(CodegenError::Msg(
                "initializer list used outside a declaration".into(),
            )),
            ExprKind::Ident(name) => {
                if self.vars.contains_key(name) || self.globals.contains_key(name) {
                    let (ptr, ty, off) = self.place(expr)?;
                    self.read_place(ptr, &ty, off)
                } else if self.lookup_fn(name).is_some() {
                    let id = self.func_id(name)?;
                    let f = self.module.declare_func_in_func(id, self.bcx.func);
                    Ok(self.bcx.ins().func_addr(self.ptr_ty, f))
                } else {
                    Err(CodegenError::Msg(format!("unknown identifier `{name}`")))
                }
            }
            ExprKind::Unary { op, expr, .. } => {
                let v = self.expr(expr)?;
                Ok(match op {
                    UnOp::Neg if self.value_ty(v) == types::F64 => self.bcx.ins().fneg(v),
                    UnOp::Neg => self.bcx.ins().ineg(v),
                    UnOp::Not => {
                        let truth = self.truthy(v)?;
                        let z = self.bcx.ins().icmp_imm_s(IntCC::Equal, truth, 0);
                        self.bcx.ins().uextend(types::I64, z)
                    }
                    UnOp::BitNot => self.bcx.ins().bnot(v),
                    UnOp::PreInc | UnOp::PostInc | UnOp::PreDec | UnOp::PostDec => {
                        return self.incdec(*op, expr);
                    }
                })
            }
            ExprKind::Binary { op, lhs, rhs } => self.binop(*op, lhs, rhs),
            ExprKind::ChainCmp { first, rest } => {
                // a<b<c → (a<b) && (b<c), with each operand evaluated once.
                let mut prev = self.expr(first)?;
                let mut prev_ty = self.expr_ty(first);
                let mut acc: Option<Value> = None;
                for (op, rhs) in rest {
                    let rhs_ty = self.expr_ty(rhs);
                    let r = self.expr(rhs)?;
                    let unsigned = unsigned_operands(prev_ty.as_ref(), rhs_ty.as_ref());
                    let cmp = self.cmp(*op, prev, r, unsigned)?;
                    acc = Some(match acc {
                        None => cmp,
                        Some(a) => self.bcx.ins().band(a, cmp),
                    });
                    prev = r;
                    prev_ty = rhs_ty;
                }
                Ok(acc.unwrap())
            }
            ExprKind::Sequence(exprs) => {
                let mut value = self.bcx.ins().iconst(types::I64, 0);
                for item in exprs {
                    value = self.expr(item)?;
                }
                Ok(value)
            }
            ExprKind::Call { callee, args } => self.call(callee, args),
            ExprKind::Addr(inner) => {
                if let ExprKind::Ident(name) = &inner.kind
                    && self.lookup_fn(name).is_some()
                {
                    let id = self.func_id(name)?;
                    let f = self.module.declare_func_in_func(id, self.bcx.func);
                    return Ok(self.bcx.ins().func_addr(self.ptr_ty, f));
                }
                let (ptr, _, off) = self.place(inner)?;
                Ok(self.place_addr(ptr, off))
            }
            ExprKind::Deref(_) | ExprKind::Index { .. } | ExprKind::Field { .. } => {
                let (ptr, ty, off) = self.place(expr)?;
                self.read_place(ptr, &ty, off)
            }
            ExprKind::Cast { expr, ty } => {
                let value = self.expr(expr)?;
                let target = clif_ty(&resolve_ty(ty, &self.sema.classes), self.ptr_ty);
                Ok(self.bitcast_or_coerce(value, target))
            }
            ExprKind::Sizeof(ty) => {
                let t = resolve_ty(ty, &self.sema.classes);
                Ok(self.bcx.ins().iconst(types::I64, t.size()))
            }
            ExprKind::Offset { class, member } => {
                let offset = self
                    .sema
                    .classes
                    .get(class)
                    .and_then(|info| info.member(member))
                    .map(|info| info.offset)
                    .ok_or_else(|| {
                        CodegenError::Msg(format!("unknown class member `{class}.{member}`"))
                    })?;
                Ok(self.bcx.ins().iconst(types::I64, offset))
            }
            ExprKind::InsBin(idx) => {
                if let Some(id) = self.bins.get(&(expr.span.file, *idx)) {
                    let global = self.module.declare_data_in_func(*id, self.bcx.func);
                    Ok(self.bcx.ins().symbol_value(self.ptr_ty, global))
                } else {
                    // Keep unresolved external DolDoc references non-null so
                    // callers can still use the visible fallback renderer.
                    Ok(self.bcx.ins().iconst(self.ptr_ty, idx.saturating_add(1)))
                }
            }
            ExprKind::DollarDollar => Ok(self.bcx.ins().iconst(types::I64, 0)),
        }
    }

    pub(crate) fn incdec(&mut self, op: UnOp, expr: &Expr) -> Result<Value, CodegenError> {
        if matches!(
            expr.kind,
            ExprKind::Ident(_)
                | ExprKind::Field { .. }
                | ExprKind::Deref(_)
                | ExprKind::Index { .. }
        ) {
            let (ptr, ty, off) = self.place(expr)?;
            if ty.is_aggregate() {
                return Err(CodegenError::Msg("cannot increment aggregate value".into()));
            }
            let cur = self.load_mem(ptr, off, &ty)?;
            let one = if ty.is_float() {
                self.bcx.ins().f64const(Ieee64::with_float(1.0))
            } else {
                let stride = match &ty {
                    Ty::Ptr(elem) => elem.size().max(1),
                    _ => 1,
                };
                self.bcx.ins().iconst(types::I64, stride)
            };
            let nxt = match (op, ty.is_float()) {
                (UnOp::PreInc | UnOp::PostInc, true) => self.bcx.ins().fadd(cur, one),
                (UnOp::PreDec | UnOp::PostDec, true) => self.bcx.ins().fsub(cur, one),
                (UnOp::PreInc | UnOp::PostInc, false) => self.bcx.ins().iadd(cur, one),
                _ => self.bcx.ins().isub(cur, one),
            };
            self.write_place(ptr, &ty, off, nxt)?;
            return Ok(match op {
                UnOp::PostInc | UnOp::PostDec => cur,
                _ => nxt,
            });
        }
        Err(CodegenError::Msg("++/-- target is not addressable".into()))
    }

    pub(crate) fn cmp(
        &mut self,
        op: BinOp,
        l: Value,
        r: Value,
        unsigned: bool,
    ) -> Result<Value, CodegenError> {
        let (l, r, float) = self.promote_numeric(l, r);
        if float {
            let cc = match op {
                BinOp::Eq => FloatCC::Equal,
                BinOp::Ne => FloatCC::NotEqual,
                BinOp::Lt => FloatCC::LessThan,
                BinOp::Le => FloatCC::LessThanOrEqual,
                BinOp::Gt => FloatCC::GreaterThan,
                BinOp::Ge => FloatCC::GreaterThanOrEqual,
                _ => return Err(CodegenError::Msg("not a comparison".into())),
            };
            let b = self.bcx.ins().fcmp(cc, l, r);
            return Ok(self.bcx.ins().uextend(types::I64, b));
        }
        let cc = match op {
            BinOp::Eq => IntCC::Equal,
            BinOp::Ne => IntCC::NotEqual,
            BinOp::Lt if unsigned => IntCC::UnsignedLessThan,
            BinOp::Le if unsigned => IntCC::UnsignedLessThanOrEqual,
            BinOp::Gt if unsigned => IntCC::UnsignedGreaterThan,
            BinOp::Ge if unsigned => IntCC::UnsignedGreaterThanOrEqual,
            BinOp::Lt => IntCC::SignedLessThan,
            BinOp::Le => IntCC::SignedLessThanOrEqual,
            BinOp::Gt => IntCC::SignedGreaterThan,
            BinOp::Ge => IntCC::SignedGreaterThanOrEqual,
            _ => return Err(CodegenError::Msg("not a cmp".into())),
        };
        let b = self.bcx.ins().icmp(cc, l, r);
        Ok(self.bcx.ins().uextend(types::I64, b))
    }

    pub(crate) fn binop(
        &mut self,
        op: BinOp,
        lhs: &Expr,
        rhs: &Expr,
    ) -> Result<Value, CodegenError> {
        if op.is_assign() {
            return self.assign(op, lhs, rhs);
        }
        if matches!(op, BinOp::And | BinOp::Or) {
            return self.short_circuit(op, lhs, rhs);
        }
        let lhs_ty = self.expr_ty(lhs);
        let rhs_ty = self.expr_ty(rhs);
        let unsigned = unsigned_operands(lhs_ty.as_ref(), rhs_ty.as_ref());
        let l = self.expr(lhs)?;
        let r = self.expr(rhs)?;
        if op.is_cmp() {
            return self.cmp(op, l, r, unsigned);
        }
        match (&lhs_ty, &rhs_ty, op) {
            (Some(Ty::Ptr(elem)), Some(Ty::Ptr(_)), BinOp::Sub) => {
                let bytes = self.bcx.ins().isub(l, r);
                let stride = self.bcx.ins().iconst(types::I64, elem.size().max(1));
                return Ok(self.bcx.ins().sdiv(bytes, stride));
            }
            (Some(Ty::Ptr(elem)), _, BinOp::Add | BinOp::Sub) => {
                let scaled = self.bcx.ins().imul_imm_s(r, elem.size().max(1));
                return Ok(if op == BinOp::Add {
                    self.bcx.ins().iadd(l, scaled)
                } else {
                    self.bcx.ins().isub(l, scaled)
                });
            }
            (_, Some(Ty::Ptr(elem)), BinOp::Add) => {
                let scaled = self.bcx.ins().imul_imm_s(l, elem.size().max(1));
                return Ok(self.bcx.ins().iadd(scaled, r));
            }
            _ => {}
        }
        let (l, r, float) = self.promote_numeric(l, r);
        if float {
            return Ok(match op {
                BinOp::Add => self.bcx.ins().fadd(l, r),
                BinOp::Sub => self.bcx.ins().fsub(l, r),
                BinOp::Mul => self.bcx.ins().fmul(l, r),
                BinOp::Div => self.bcx.ins().fdiv(l, r),
                BinOp::Power => {
                    let results = self.call_import("tos_PowF64", &[l, r])?;
                    self.after_call()?;
                    results[0]
                }
                BinOp::And | BinOp::Or | BinOp::XorBool => {
                    let a = self.truthy(l)?;
                    let b = self.truthy(r)?;
                    let value = match op {
                        BinOp::And => self.bcx.ins().band(a, b),
                        BinOp::Or => self.bcx.ins().bor(a, b),
                        _ => self.bcx.ins().bxor(a, b),
                    };
                    self.bcx.ins().uextend(types::I64, value)
                }
                _ => {
                    return Err(CodegenError::Msg(format!(
                        "operator {op:?} is invalid for F64"
                    )));
                }
            });
        }
        Ok(match op {
            BinOp::Add => self.bcx.ins().iadd(l, r),
            BinOp::Sub => self.bcx.ins().isub(l, r),
            BinOp::Mul => self.bcx.ins().imul(l, r),
            BinOp::Div => self.int_div(l, r, unsigned, false)?,
            BinOp::Mod => self.int_div(l, r, unsigned, true)?,
            BinOp::BitAnd => self.bcx.ins().band(l, r),
            BinOp::BitOr => self.bcx.ins().bor(l, r),
            BinOp::BitXor => self.bcx.ins().bxor(l, r),
            BinOp::Shl => self.bcx.ins().ishl(l, r),
            BinOp::Shr if unsigned => self.bcx.ins().ushr(l, r),
            BinOp::Shr => self.bcx.ins().sshr(l, r),
            BinOp::And => {
                let z = self.bcx.ins().iconst(types::I64, 0);
                let a = self.bcx.ins().icmp(IntCC::NotEqual, l, z);
                let b = self.bcx.ins().icmp(IntCC::NotEqual, r, z);
                let c = self.bcx.ins().band(a, b);
                self.bcx.ins().uextend(types::I64, c)
            }
            BinOp::Or => {
                let z = self.bcx.ins().iconst(types::I64, 0);
                let a = self.bcx.ins().icmp(IntCC::NotEqual, l, z);
                let b = self.bcx.ins().icmp(IntCC::NotEqual, r, z);
                let c = self.bcx.ins().bor(a, b);
                self.bcx.ins().uextend(types::I64, c)
            }
            BinOp::XorBool => {
                let z = self.bcx.ins().iconst(types::I64, 0);
                let a = self.bcx.ins().icmp(IntCC::NotEqual, l, z);
                let b = self.bcx.ins().icmp(IntCC::NotEqual, r, z);
                let c = self.bcx.ins().bxor(a, b);
                self.bcx.ins().uextend(types::I64, c)
            }
            BinOp::Power => {
                let results = self.call_import("tos_PowI64", &[l, r])?;
                self.after_call()?;
                results[0]
            }
            _ => return Err(CodegenError::Msg(format!("binop {op:?}"))),
        })
    }

    pub(crate) fn short_circuit(
        &mut self,
        op: BinOp,
        lhs: &Expr,
        rhs: &Expr,
    ) -> Result<Value, CodegenError> {
        let lhs = self.expr(lhs)?;
        let lhs = self.truthy(lhs)?;
        let rhs_block = self.bcx.create_block();
        let join = self.bcx.create_block();
        self.bcx.append_block_param(join, types::I64);

        let zero = self.bcx.ins().iconst(types::I64, 0);
        let one = self.bcx.ins().iconst(types::I64, 1);
        let zero_arg = [zero.into()];
        let one_arg = [one.into()];
        match op {
            BinOp::And => self.bcx.ins().brif(lhs, rhs_block, &[], join, &zero_arg),
            BinOp::Or => self.bcx.ins().brif(lhs, join, &one_arg, rhs_block, &[]),
            _ => unreachable!(),
        };

        self.bcx.switch_to_block(rhs_block);
        self.bcx.seal_block(rhs_block);
        let rhs = self.expr(rhs)?;
        let rhs = self.truthy(rhs)?;
        let rhs = self.bcx.ins().uextend(types::I64, rhs);
        let rhs_arg = [rhs.into()];
        self.bcx.ins().jump(join, &rhs_arg);

        self.bcx.switch_to_block(join);
        self.bcx.seal_block(join);
        Ok(self.bcx.block_params(join)[0])
    }

    pub(crate) fn assign(
        &mut self,
        op: BinOp,
        lhs: &Expr,
        rhs: &Expr,
    ) -> Result<Value, CodegenError> {
        let r = self.expr(rhs)?;
        if matches!(
            lhs.kind,
            ExprKind::Ident(_)
                | ExprKind::Field { .. }
                | ExprKind::Deref(_)
                | ExprKind::Index { .. }
        ) {
            let (ptr, ty, off) = self.place(lhs)?;
            let unsigned = unsigned_operands(Some(&ty), self.expr_ty(rhs).as_ref());
            if ty.is_aggregate() && op != BinOp::Assign {
                return Err(CodegenError::Msg(
                    "compound assignment is invalid for aggregates".into(),
                ));
            }
            let r = if ty.is_aggregate() {
                r
            } else {
                self.coerce_to(r, clif_ty(&ty, self.ptr_ty))
            };
            let val = if op == BinOp::Assign {
                r
            } else {
                let cur = self.load_mem(ptr, off, &ty)?;
                let r = if matches!(op, BinOp::AddEq | BinOp::SubEq) {
                    if let Ty::Ptr(elem) = &ty {
                        self.bcx.ins().imul_imm_s(r, elem.size().max(1))
                    } else {
                        r
                    }
                } else {
                    r
                };
                match (op, ty.is_float()) {
                    (BinOp::AddEq, true) => self.bcx.ins().fadd(cur, r),
                    (BinOp::SubEq, true) => self.bcx.ins().fsub(cur, r),
                    (BinOp::MulEq, true) => self.bcx.ins().fmul(cur, r),
                    (BinOp::DivEq, true) => self.bcx.ins().fdiv(cur, r),
                    (BinOp::AddEq, false) => self.bcx.ins().iadd(cur, r),
                    (BinOp::SubEq, false) => self.bcx.ins().isub(cur, r),
                    (BinOp::MulEq, false) => self.bcx.ins().imul(cur, r),
                    (BinOp::DivEq, false) => self.int_div(cur, r, unsigned, false)?,
                    (BinOp::ModEq, false) => self.int_div(cur, r, unsigned, true)?,
                    (BinOp::AndEq, false) => self.bcx.ins().band(cur, r),
                    (BinOp::OrEq, false) => self.bcx.ins().bor(cur, r),
                    (BinOp::XorEq, false) => self.bcx.ins().bxor(cur, r),
                    (BinOp::ShlEq, false) => self.bcx.ins().ishl(cur, r),
                    (BinOp::ShrEq, false) if unsigned => self.bcx.ins().ushr(cur, r),
                    (BinOp::ShrEq, false) => self.bcx.ins().sshr(cur, r),
                    _ => r,
                }
            };
            self.write_place(ptr, &ty, off, val)?;
            return Ok(val);
        }
        Err(CodegenError::Msg(
            "assignment target is not addressable".into(),
        ))
    }
}
