use crate::*;

pub(crate) fn pattern_may_gc(p: &Pattern) -> bool {
    match p {
        Pattern::Binary(segs) => segs
            .iter()
            .any(|s| matches!(parse_seg_spec(&s.spec), Ok(sp) if sp.kind.allocates())),
        Pattern::Alias(_, inner) => pattern_may_gc(inner),
        Pattern::Tuple(ps) => ps.iter().any(pattern_may_gc),
        Pattern::Cons(h, t) => pattern_may_gc(h) || pattern_may_gc(t),
        Pattern::Map(pairs) => pairs
            .iter()
            .any(|(key, sub)| map_key_may_gc(key) || pattern_may_gc(sub)),
        _ => false,
    }
}

/// The evaluation of a key in a map pattern allocates, for example for the key
/// `~{}~`.
fn map_key_may_gc(key: &Expr) -> bool {
    !matches!(key, Expr::Var(_) | Expr::Lit(_)) && !is_static_term(key)
}

/// Collects the variables of a function body. Each one has its own slot in the
/// frame.
fn frame_vars(e: &Expr, vars: &mut BTreeSet<String>) {
    match e {
        Expr::Var(_) | Expr::Lit(_) | Expr::FunRef { .. } | Expr::Fun(_) => {}
        Expr::Tuple(items) | Expr::Values(items) => items.iter().for_each(|i| frame_vars(i, vars)),
        Expr::Cons(h, t) => {
            frame_vars(h, vars);
            frame_vars(t, vars);
        }
        Expr::Let {
            vars: vs,
            arg,
            body,
        } => {
            vars.extend(vs.iter().cloned());
            frame_vars(arg, vars);
            frame_vars(body, vars);
        }
        Expr::LetRec { body, .. } => {
            frame_vars(body, vars);
        }
        Expr::Apply { args, .. } => args.iter().for_each(|a| frame_vars(a, vars)),
        Expr::CallDyn { module, name, args } => {
            frame_vars(module, vars);
            frame_vars(name, vars);
            args.iter().for_each(|a| frame_vars(a, vars));
        }
        Expr::Call { args, .. } | Expr::PrimOp { args, .. } => {
            args.iter().for_each(|a| frame_vars(a, vars))
        }
        Expr::Case { arg, clauses } => {
            frame_vars(arg, vars);
            for c in clauses {
                let mut pvars = Vec::new();
                c.patterns.iter().for_each(|p| pattern_vars(p, &mut pvars));
                vars.extend(pvars);
                for p in &c.patterns {
                    p.for_each_expr(&mut |x| frame_vars(x, vars));
                }
                frame_vars(&c.guard, vars);
                frame_vars(&c.body, vars);
            }
        }
        Expr::Try {
            arg,
            vars: vs,
            body,
            evars,
            handler,
        } => {
            vars.extend(vs.iter().cloned());
            vars.extend(evars.iter().cloned());
            frame_vars(arg, vars);
            frame_vars(body, vars);
            frame_vars(handler, vars);
        }
        Expr::Binary(segs) => {
            for s in segs {
                frame_vars(&s.value, vars);
                s.spec.exprs().into_iter().for_each(|x| frame_vars(x, vars));
            }
        }
        Expr::Map { pairs, update } => {
            for (k, _, v) in pairs {
                frame_vars(k, vars);
                frame_vars(v, vars);
            }
            if let Some(u) = update {
                frame_vars(u, vars);
            }
        }
        Expr::Do(a, b) => {
            frame_vars(a, vars);
            frame_vars(b, vars);
        }
    }
}

impl<'ctx, 'p> Cg<'ctx, 'p> {
    pub(crate) fn setup_frame(
        &self,
        body: &Expr,
        var_names: &[String],
        letrec_sibs: &[FunName],
    ) -> CgResult<()> {
        self.var_slots.borrow_mut().clear();
        self.frame_alloca.set(None);
        self.frame_memset.set(None);
        self.frame_len_store.set(None);
        self.frame_skip.set(0);
        let mut letrec: HashSet<FunName> = letrec_sibs.iter().cloned().collect();
        if !expr_may_gc(body, &self.module_name, self.gc_set, &mut letrec) {
            self.cur_frame.set(None);
            return Ok(());
        }

        let mut vars: BTreeSet<String> = var_names.iter().cloned().collect();
        frame_vars(body, &mut vars);
        let nvars = vars.len() as u64;

        let skip;
        {
            let mut slots = self.var_slots.borrow_mut();
            for v in var_names {
                if !slots.contains_key(v) {
                    let i = slots.len() as u64;
                    slots.insert(v.clone(), i);
                }
            }
            skip = slots.len() as u64;
            for v in vars.iter() {
                if !slots.contains_key(v.as_str()) {
                    let i = slots.len() as u64;
                    slots.insert(v.clone(), i);
                }
            }
        }
        self.next_slot.set(nvars);
        self.peak_slot.set(nvars);
        self.used_slot.set(nvars);
        self.filled_slots.take();
        self.frame_skip.set(skip);

        // The number of slots is known only after the body. `patch_frame` writes
        // it into the alloca, the length, and the memset.
        let unknown = self.i64t.const_int(1, false);
        let frame = self
            .builder
            .build_array_alloca(self.i64t, unknown, "gc.frame")
            .map_err(be)?;
        self.frame_alloca.set(frame.as_instruction());
        let ctx = self.ctx_val();
        let prev = self.mem_load(ctx, CTX_ROOTS, MemKind::Ctx)?;
        self.mem_store(frame, 0, prev, MemKind::Frame)?;
        let len_slot = unsafe {
            self.builder
                .build_in_bounds_gep(self.i64t, frame, &[self.i64t.const_int(1, false)], "len")
                .map_err(be)?
        };
        let len_store = self.builder.build_store(len_slot, unknown).map_err(be)?;
        let _ = len_store.set_metadata(self.tbaa_frame, self.tbaa_kind);
        self.frame_len_store.set(Some(len_store));
        let slots = unsafe {
            self.builder
                .build_in_bounds_gep(
                    self.i64t,
                    frame,
                    &[self.i64t.const_int(2 + skip, false)],
                    "slots",
                )
                .map_err(be)?
        };
        let ms = self
            .builder
            .build_memset(slots, 8, self.ctx.i8_type().const_zero(), unknown)
            .map_err(be)?;
        self.frame_memset.set(ms.as_instruction());
        let frame_int = self
            .builder
            .build_ptr_to_int(frame, self.i64t, "frame.addr")
            .map_err(be)?;
        self.mem_store(ctx, CTX_ROOTS, frame_int, MemKind::Ctx)?;
        self.cur_frame.set(Some(frame));
        Ok(())
    }

    pub(crate) fn patch_frame(&self) {
        let peak = self.peak_slot.get();
        if let Some(alloca) = self.frame_alloca.take() {
            let ok = alloca.set_operand(0, self.i64t.const_int(peak + 2, false));
            debug_assert!(ok, "frame size operand patch failed");
        }
        if let Some(ls) = self.frame_len_store.take() {
            let ok = ls.set_operand(0, self.i64t.const_int(peak, false));
            debug_assert!(ok, "frame len store operand patch failed");
        }
        if let Some(ms) = self.frame_memset.take() {
            let skip = self.frame_skip.get();
            let ok = ms.set_operand(2, self.i64t.const_int((peak - skip) * 8, false));
            debug_assert!(ok, "frame memset size operand patch failed");
        }
    }

    pub(crate) fn pop_frame(&self) -> CgResult<()> {
        if let Some(frame) = self.cur_frame.get() {
            let prev = self.mem_load(frame, 0, MemKind::Frame)?;
            self.mem_store(self.ctx_val(), CTX_ROOTS, prev, MemKind::Ctx)?;
        }
        Ok(())
    }

    pub(crate) fn emit_ret(&self, v: IntValue<'ctx>) -> CgResult<()> {
        self.pop_frame()?;
        self.builder.build_return(Some(&v)).map_err(be)?;
        Ok(())
    }

    pub(crate) fn reason_pair(&self, tag: &str, v: IntValue<'ctx>) -> CgResult<IntValue<'ctx>> {
        let call = self
            .builder
            .build_call(
                self.rt_alloc_reason(),
                &[
                    self.ctx_val().into(),
                    self.i64t.const_int(3, false).into(),
                    self.i64t.const_zero().into(),
                ],
                "exc.reason",
            )
            .map_err(be)?;
        let p = call_result(call)?.into_pointer_value();
        self.store_word(p, 0, self.i64t.const_int((2 << 8) | KIND_TUPLE, false))?;
        let tag_atom = self.atom_term(tag)?;
        self.store_word(p, 1, tag_atom)?;
        self.store_word(p, 2, v)?;
        self.builder
            .build_ptr_to_int(p, self.i64t, "reason")
            .map_err(be)
    }

    pub(crate) fn slot_ptr(&self, idx: u64) -> CgResult<PointerValue<'ctx>> {
        let frame = self.cur_frame.get().expect("slot in frameless function");
        unsafe {
            self.builder
                .build_in_bounds_gep(
                    self.i64t,
                    frame,
                    &[self.i64t.const_int(2 + idx, false)],
                    "slot",
                )
                .map_err(be)
        }
    }

    pub(crate) fn alloc_temp(&self) -> u64 {
        let n = self.next_slot.get();
        self.next_slot.set(n + 1);
        self.used_slot.set(self.used_slot.get().max(n + 1));
        if n + 1 > self.peak_slot.get() {
            self.peak_slot.set(n + 1);
        }
        n
    }

    pub(crate) fn spill(&self, v: IntValue<'ctx>) -> CgResult<u64> {
        let idx = self.alloc_temp();
        let p = self.slot_ptr(idx)?;
        let inst = self.builder.build_store(p, v).map_err(be)?;
        let _ = inst.set_metadata(self.tbaa_frame, self.tbaa_kind);
        Ok(idx)
    }

    pub(crate) fn reload(&self, idx: u64) -> CgResult<IntValue<'ctx>> {
        let p = self.slot_ptr(idx)?;
        let v = self
            .builder
            .build_load(self.i64t, p, "reload")
            .map_err(be)?;
        if let Some(inst) = v.as_instruction_value() {
            let _ = inst.set_metadata(self.tbaa_frame, self.tbaa_kind);
        }
        Ok(v.into_int_value())
    }

    pub(crate) fn bind_var(
        &self,
        scope: &mut Scope<'ctx>,
        name: &str,
        v: IntValue<'ctx>,
    ) -> CgResult<()> {
        if self.framed() {
            let idx = *self
                .var_slots
                .borrow()
                .get(name)
                .unwrap_or_else(|| panic!("no slot preassigned for variable {}", name));
            let p = self.slot_ptr(idx)?;
            let inst = self.builder.build_store(p, v).map_err(be)?;
            let _ = inst.set_metadata(self.tbaa_frame, self.tbaa_kind);
            scope.vars.insert(name.to_string(), Binding::Slot(idx));
            self.filled_slots.borrow_mut().insert(idx);
        } else {
            scope.vars.insert(name.to_string(), Binding::Reg(v));
        }
        Ok(())
    }

    pub(crate) fn read_var(&self, scope: &Scope<'ctx>, name: &str) -> CgResult<IntValue<'ctx>> {
        match scope.vars.get(name) {
            Some(Binding::Reg(v)) => Ok(*v),
            Some(Binding::Slot(idx)) => self.reload(*idx),
            None => Err(format!("unbound variable {}", name)),
        }
    }
}
