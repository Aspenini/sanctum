//! Statement lowering.

use super::*;

impl FnCg<'_, '_> {
    pub(crate) fn stmt(&mut self, stmt: &Stmt) -> Result<(), CodegenError> {
        match stmt {
            Stmt::Empty { .. } | Stmt::NoWarn { .. } | Stmt::Fn(_) => Ok(()),
            Stmt::Label { name, .. } => {
                let block = *self
                    .labels
                    .get(name)
                    .ok_or_else(|| CodegenError::Msg(format!("unknown label `{name}`")))?;
                if !self.bcx.is_unreachable() {
                    self.bcx.ins().jump(block, &[]);
                }
                self.bcx.switch_to_block(block);
                Ok(())
            }
            Stmt::Goto { label, .. } => {
                let block = *self
                    .labels
                    .get(label)
                    .ok_or_else(|| CodegenError::Msg(format!("unknown label `{label}`")))?;
                self.bcx.ins().jump(block, &[]);
                let dead = self.bcx.create_block();
                self.bcx.switch_to_block(dead);
                Ok(())
            }
            Stmt::Block { stmts, .. } => {
                for s in stmts {
                    self.stmt(s)?;
                }
                Ok(())
            }
            Stmt::Expr { expr, .. } => {
                let _ = self.expr(expr)?;
                Ok(())
            }
            Stmt::Decl(v) => {
                let ty = resolve_ty(&v.ty, &self.sema.classes);
                if self.module_scope {
                    let info = self.globals.get(&v.name).cloned().ok_or_else(|| {
                        CodegenError::Msg(format!("global `{}` was not declared", v.name))
                    })?;
                    let global = self.module.declare_data_in_func(info.id, self.bcx.func);
                    let ptr = self.bcx.ins().symbol_value(self.ptr_ty, global);
                    if let Some(init) = &v.init {
                        let ptr = self.place_addr(ptr, info.offset);
                        self.initialize(ptr, &info.ty, init)?;
                    }
                    return Ok(());
                }
                if v.static_ {
                    let (id, ty) = self
                        .local_statics
                        .get(&(self.current_link.clone(), v.name.clone()))
                        .cloned()
                        .ok_or_else(|| {
                            CodegenError::Msg(format!("static `{}` was not declared", v.name))
                        })?;
                    self.vars
                        .insert(v.name.clone(), (LocalStorage::Static(id), ty));
                    return Ok(());
                }
                if ty.is_aggregate() {
                    if let Some(offset) = self.env_offsets.get(&v.name).copied() {
                        let env = self.own_env_ptr()?;
                        let ptr = self.place_addr(env, offset);
                        self.memset(ptr, 0, ty.size())?;
                        if let Some(init) = &v.init {
                            self.initialize(ptr, &ty, init)?;
                        }
                        self.vars
                            .insert(v.name.clone(), (LocalStorage::Env(offset), ty));
                        return Ok(());
                    }
                    let sz = ty.size().max(8) as u32;
                    let slot = self.bcx.create_sized_stack_slot(StackSlotData::new(
                        StackSlotKind::ExplicitSlot,
                        sz,
                        3,
                    ));
                    let ptr = self.bcx.ins().stack_addr(self.ptr_ty, slot, 0);
                    self.memset(ptr, 0, ty.size())?;
                    if let Some(init) = &v.init {
                        self.initialize(ptr, &ty, init)?;
                    }
                    let var = self.bcx.declare_var(self.ptr_ty);
                    self.bcx.def_var(var, ptr);
                    self.vars
                        .insert(v.name.clone(), (LocalStorage::Value(var), ty));
                    return Ok(());
                }
                let cty = clif_ty(&ty, self.ptr_ty);
                let init = if let Some(e) = &v.init {
                    self.expr(e)?
                } else {
                    self.zero(cty)
                };
                self.define_local(v.name.clone(), ty, init)
            }
            Stmt::If {
                cond, then, else_, ..
            } => {
                let cv = self.expr(cond)?;
                let c = self.truthy(cv)?;
                let then_b = self.bcx.create_block();
                let else_b = self.bcx.create_block();
                let join = self.bcx.create_block();
                self.bcx.ins().brif(c, then_b, &[], else_b, &[]);
                self.bcx.switch_to_block(then_b);
                self.bcx.seal_block(then_b);
                self.stmt(then)?;
                if !self.bcx.is_unreachable() {
                    self.bcx.ins().jump(join, &[]);
                }
                self.bcx.switch_to_block(else_b);
                self.bcx.seal_block(else_b);
                if let Some(e) = else_ {
                    self.stmt(e)?;
                }
                if !self.bcx.is_unreachable() {
                    self.bcx.ins().jump(join, &[]);
                }
                self.bcx.switch_to_block(join);
                self.bcx.seal_block(join);
                Ok(())
            }
            Stmt::While { cond, body, .. } => {
                let header = self.bcx.create_block();
                let body_b = self.bcx.create_block();
                let exit = self.bcx.create_block();
                self.bcx.ins().jump(header, &[]);
                self.bcx.switch_to_block(header);
                let cv = self.expr(cond)?;
                let c = self.truthy(cv)?;
                self.bcx.ins().brif(c, body_b, &[], exit, &[]);
                self.bcx.switch_to_block(body_b);
                self.break_targets.push(exit);
                self.stmt(body)?;
                self.break_targets.pop();
                if !self.bcx.is_unreachable() {
                    self.bcx.ins().jump(header, &[]);
                }
                self.bcx.seal_block(header);
                self.bcx.seal_block(body_b);
                self.bcx.switch_to_block(exit);
                self.bcx.seal_block(exit);
                Ok(())
            }
            Stmt::DoWhile { body, cond, .. } => {
                let body_block = self.bcx.create_block();
                let condition_block = self.bcx.create_block();
                let exit = self.bcx.create_block();
                self.bcx.ins().jump(body_block, &[]);

                self.bcx.switch_to_block(body_block);
                self.break_targets.push(exit);
                self.stmt(body)?;
                self.break_targets.pop();
                if !self.bcx.is_unreachable() {
                    self.bcx.ins().jump(condition_block, &[]);
                }

                self.bcx.switch_to_block(condition_block);
                self.bcx.seal_block(condition_block);
                let condition = self.expr(cond)?;
                let condition = self.truthy(condition)?;
                self.bcx.ins().brif(condition, body_block, &[], exit, &[]);
                self.bcx.seal_block(body_block);

                self.bcx.switch_to_block(exit);
                self.bcx.seal_block(exit);
                Ok(())
            }
            Stmt::For {
                init,
                cond,
                inc,
                body,
                ..
            } => {
                if let Some(i) = init {
                    self.stmt(i)?;
                }
                let header = self.bcx.create_block();
                let body_b = self.bcx.create_block();
                let exit = self.bcx.create_block();
                self.bcx.ins().jump(header, &[]);
                self.bcx.switch_to_block(header);
                let c = if let Some(c) = cond {
                    let cv = self.expr(c)?;
                    self.truthy(cv)?
                } else {
                    self.bcx.ins().iconst(types::I8, 1)
                };
                self.bcx.ins().brif(c, body_b, &[], exit, &[]);
                self.bcx.switch_to_block(body_b);
                self.break_targets.push(exit);
                self.stmt(body)?;
                self.break_targets.pop();
                if let Some(i) = inc {
                    let _ = self.expr(i)?;
                }
                if !self.bcx.is_unreachable() {
                    self.bcx.ins().jump(header, &[]);
                }
                self.bcx.seal_block(header);
                self.bcx.seal_block(body_b);
                self.bcx.switch_to_block(exit);
                self.bcx.seal_block(exit);
                Ok(())
            }
            Stmt::Switch { expr, body, .. } => {
                let unsigned = self.expr_ty(expr).is_some_and(|ty| ty.is_unsigned());
                let switch_value = self.expr(expr)?;
                let exit = self.bcx.create_block();
                let mut flat = Vec::new();
                let mut groups = Vec::new();
                flatten_switch_body(body, &mut flat, &mut groups, None);
                let case_positions: Vec<usize> = flat
                    .iter()
                    .enumerate()
                    .filter_map(|(index, stmt)| {
                        matches!(stmt.stmt, Stmt::Case { .. }).then_some(index)
                    })
                    .collect();
                if case_positions.is_empty() {
                    self.bcx.ins().jump(exit, &[]);
                    self.bcx.switch_to_block(exit);
                    self.bcx.seal_block(exit);
                    return Ok(());
                }
                let case_blocks: Vec<Block> = case_positions
                    .iter()
                    .map(|_| self.bcx.create_block())
                    .collect();
                let entry_blocks: Vec<Block> = case_positions
                    .iter()
                    .enumerate()
                    .map(|(index, pos)| {
                        if flat[*pos].group.is_some() {
                            self.bcx.create_block()
                        } else {
                            case_blocks[index]
                        }
                    })
                    .collect();
                let mut group_cases = vec![Vec::new(); groups.len()];
                for (case_index, pos) in case_positions.iter().enumerate() {
                    if let Some(group) = flat[*pos].group {
                        group_cases[group].push(case_index);
                    }
                }
                let group_tails: Vec<Option<Block>> = group_cases
                    .iter()
                    .map(|cases| (!cases.is_empty()).then(|| self.bcx.create_block()))
                    .collect();
                let default = case_positions.iter().enumerate().find_map(|(i, pos)| {
                    matches!(flat[*pos].stmt, Stmt::Case { value: None, .. })
                        .then_some(entry_blocks[i])
                });

                for (case_index, pos) in case_positions.iter().enumerate() {
                    let Stmt::Case {
                        value, range_end, ..
                    } = flat[*pos].stmt
                    else {
                        unreachable!()
                    };
                    let Some(value) = value else { continue };
                    let low = self.expr(value)?;
                    let low = self.coerce_to(low, self.value_ty(switch_value));
                    let condition = if let Some(end) = range_end {
                        let high = self.expr(end)?;
                        let high = self.coerce_to(high, self.value_ty(switch_value));
                        let ge_cc = if unsigned {
                            IntCC::UnsignedGreaterThanOrEqual
                        } else {
                            IntCC::SignedGreaterThanOrEqual
                        };
                        let le_cc = if unsigned {
                            IntCC::UnsignedLessThanOrEqual
                        } else {
                            IntCC::SignedLessThanOrEqual
                        };
                        let ge = self.bcx.ins().icmp(ge_cc, switch_value, low);
                        let le = self.bcx.ins().icmp(le_cc, switch_value, high);
                        self.bcx.ins().band(ge, le)
                    } else {
                        self.bcx.ins().icmp(IntCC::Equal, switch_value, low)
                    };
                    let next_test = self.bcx.create_block();
                    self.bcx
                        .ins()
                        .brif(condition, entry_blocks[case_index], &[], next_test, &[]);
                    self.bcx.switch_to_block(next_test);
                    self.bcx.seal_block(next_test);
                }
                self.bcx.ins().jump(default.unwrap_or(exit), &[]);

                // A HolyC `start:` group is a nested switch over the same
                // expression. Its front porch runs before every grouped case.
                for (case_index, pos) in case_positions.iter().enumerate() {
                    let Some(group) = flat[*pos].group else {
                        continue;
                    };
                    self.bcx.switch_to_block(entry_blocks[case_index]);
                    self.break_targets.push(group_tails[group].unwrap());
                    let first_case = case_positions[group_cases[group][0]];
                    for item in &flat[groups[group].start..first_case] {
                        self.stmt(item.stmt)?;
                    }
                    self.break_targets.pop();
                    if !self.bcx.is_unreachable() {
                        self.bcx.ins().jump(case_blocks[case_index], &[]);
                    }
                }

                for (case_index, pos) in case_positions.iter().enumerate() {
                    self.bcx.switch_to_block(case_blocks[case_index]);
                    let group = flat[*pos].group;
                    let next_case = case_positions.get(case_index + 1).copied();
                    let end = match group {
                        Some(group) => next_case
                            .filter(|next| flat[*next].group == Some(group))
                            .unwrap_or(groups[group].end),
                        None => next_case.unwrap_or(flat.len()),
                    };
                    self.break_targets
                        .push(group.and_then(|group| group_tails[group]).unwrap_or(exit));
                    for item in &flat[pos + 1..end] {
                        self.stmt(item.stmt)?;
                    }
                    self.break_targets.pop();
                    if !self.bcx.is_unreachable() {
                        let next = if let Some(group) = group {
                            next_case
                                .filter(|next| flat[*next].group == Some(group))
                                .map(|_| case_blocks[case_index + 1])
                                .unwrap_or(group_tails[group].unwrap())
                        } else {
                            case_blocks.get(case_index + 1).copied().unwrap_or(exit)
                        };
                        self.bcx.ins().jump(next, &[]);
                    }
                }

                // `break` inside a grouped case lands after `end:` so the
                // shared back porch executes before leaving the outer switch.
                for (group, tail) in group_tails.iter().enumerate() {
                    let Some(tail) = tail else { continue };
                    self.bcx.switch_to_block(*tail);
                    let start = groups[group].end;
                    let end = (start..flat.len())
                        .find(|index| {
                            matches!(flat[*index].stmt, Stmt::Case { .. })
                                || flat[*index].group.is_some()
                        })
                        .unwrap_or(flat.len());
                    self.break_targets.push(exit);
                    for item in &flat[start..end] {
                        self.stmt(item.stmt)?;
                    }
                    self.break_targets.pop();
                    if !self.bcx.is_unreachable() {
                        let next = case_positions
                            .iter()
                            .position(|position| *position >= end)
                            .map(|index| entry_blocks[index])
                            .unwrap_or(exit);
                        self.bcx.ins().jump(next, &[]);
                    }
                }
                for block in &case_blocks {
                    self.bcx.seal_block(*block);
                }
                for (entry, body) in entry_blocks.iter().zip(&case_blocks) {
                    if entry != body {
                        self.bcx.seal_block(*entry);
                    }
                }
                for block in group_tails.into_iter().flatten() {
                    self.bcx.seal_block(block);
                }
                self.bcx.switch_to_block(exit);
                self.bcx.seal_block(exit);
                Ok(())
            }
            Stmt::Return { expr, .. } => {
                match (expr, self.ret_ty) {
                    (Some(e), Some(_)) => {
                        let v = self.expr(e)?;
                        let v = self.coerce_to(v, self.ret_ty.unwrap());
                        self.pop_env()?;
                        self.bcx.ins().return_(&[v]);
                    }
                    (Some(e), None) => {
                        let _ = self.expr(e)?;
                        self.pop_env()?;
                        self.bcx.ins().return_(&[]);
                    }
                    (None, Some(ty)) => {
                        let z = self.zero(ty);
                        self.pop_env()?;
                        self.bcx.ins().return_(&[z]);
                    }
                    (None, None) => {
                        self.pop_env()?;
                        self.bcx.ins().return_(&[]);
                    }
                }
                let dead = self.bcx.create_block();
                self.bcx.switch_to_block(dead);
                Ok(())
            }
            Stmt::Break { .. } => {
                let target = self.break_targets.last().copied().ok_or_else(|| {
                    CodegenError::Msg("break used outside a loop or switch".into())
                })?;
                self.bcx.ins().jump(target, &[]);
                let dead = self.bcx.create_block();
                self.bcx.switch_to_block(dead);
                Ok(())
            }
            Stmt::Start { body, .. } => {
                for stmt in body {
                    if !matches!(stmt, Stmt::Case { .. }) {
                        self.stmt(stmt)?;
                    }
                }
                Ok(())
            }
            Stmt::Try { body, catch, .. } => {
                let catch_block = self.bcx.create_block();
                let join = self.bcx.create_block();
                let body_block = self.bcx.create_block();
                // Give `catch` a predecessor even if the body never throws.
                let never = self.bcx.ins().iconst(types::I8, 0);
                self.bcx
                    .ins()
                    .brif(never, catch_block, &[], body_block, &[]);
                self.bcx.switch_to_block(body_block);
                self.bcx.seal_block(body_block);
                self.catch_targets.push(catch_block);
                self.stmt(body)?;
                self.catch_targets.pop();
                if !self.bcx.is_unreachable() {
                    self.bcx.ins().jump(join, &[]);
                }
                self.bcx.switch_to_block(catch_block);
                let _ = self.call_import("tos_ClearExcept", &[])?;
                self.stmt(catch)?;
                if !self.bcx.is_unreachable() {
                    self.bcx.ins().jump(join, &[]);
                }
                self.bcx.switch_to_block(join);
                Ok(())
            }
            Stmt::Throw { expr, .. } => {
                let value = self.expr(expr)?;
                let _ = self.call_import("tos_Throw", &[value])?;
                if let Some(catch) = self.catch_targets.last().copied() {
                    self.bcx.ins().jump(catch, &[]);
                } else {
                    self.emit_unwind_return();
                }
                let dead = self.bcx.create_block();
                self.bcx.switch_to_block(dead);
                Ok(())
            }
            other => Err(CodegenError::Msg(format!(
                "statement not implemented: {other:?}"
            ))),
        }
    }
}
