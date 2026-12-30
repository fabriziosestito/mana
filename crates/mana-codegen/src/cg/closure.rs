use crate::*;

/// The Erlang compiler emits nested single-member letrecs for shared match
/// continuations. It annotates them `letrec_goto`. The body of an inner
/// label calls an outer label.
pub(crate) fn flatten_letrec<'a>(
    defs: &[(FunName, Fun)],
    body: &'a Expr,
) -> (Vec<(FunName, Fun)>, &'a Expr) {
    let mut group: Vec<(FunName, Fun)> = defs.to_vec();
    let mut cur = body;
    while let Expr::LetRec {
        defs: inner_defs,
        body: inner_body,
    } = cur
    {
        let collides = inner_defs
            .iter()
            .any(|(n, _)| group.iter().any(|(m, _)| m == n));
        if collides {
            break;
        }
        group.extend(inner_defs.iter().cloned());
        cur = inner_body;
    }
    (group, cur)
}

pub(crate) fn free_vars(e: &Expr, bound: &mut HashSet<String>, out: &mut BTreeSet<String>) {
    match e {
        Expr::Var(v) => {
            if !bound.contains(v) {
                out.insert(v.clone());
            }
        }
        Expr::Lit(_) | Expr::FunRef { .. } => {}
        Expr::Tuple(items) | Expr::Values(items) => {
            items.iter().for_each(|i| free_vars(i, bound, out))
        }
        Expr::Cons(h, t) => {
            free_vars(h, bound, out);
            free_vars(t, bound, out);
        }
        Expr::Fun(f) => {
            let added: Vec<&String> = f
                .params
                .iter()
                .filter(|p| bound.insert((*p).clone()))
                .collect();
            free_vars(&f.body, bound, out);
            for p in added {
                bound.remove(p);
            }
        }
        Expr::Let { vars, arg, body } => {
            free_vars(arg, bound, out);
            let added: Vec<&String> = vars.iter().filter(|v| bound.insert((*v).clone())).collect();
            free_vars(body, bound, out);
            for v in added {
                bound.remove(v);
            }
        }
        Expr::LetRec { defs, body } => {
            for (_, f) in defs {
                let added: Vec<&String> = f
                    .params
                    .iter()
                    .filter(|p| bound.insert((*p).clone()))
                    .collect();
                free_vars(&f.body, bound, out);
                for p in added {
                    bound.remove(p);
                }
            }
            free_vars(body, bound, out);
        }
        Expr::Apply { target, args } => {
            if let ApplyTarget::Var(v) = target {
                if !bound.contains(v) {
                    out.insert(v.clone());
                }
            }
            args.iter().for_each(|a| free_vars(a, bound, out));
        }
        Expr::CallDyn { module, name, args } => {
            free_vars(module, bound, out);
            free_vars(name, bound, out);
            args.iter().for_each(|a| free_vars(a, bound, out));
        }
        Expr::Call { args, .. } | Expr::PrimOp { args, .. } => {
            args.iter().for_each(|a| free_vars(a, bound, out))
        }
        Expr::Case { arg, clauses } => {
            free_vars(arg, bound, out);
            for c in clauses {
                let mut pvars = Vec::new();
                c.patterns.iter().for_each(|p| pattern_vars(p, &mut pvars));
                let added: Vec<String> = pvars
                    .into_iter()
                    .filter(|v| bound.insert(v.clone()))
                    .collect();
                // A segment size can name a variable of the same pattern.
                for p in &c.patterns {
                    p.for_each_expr(&mut |x| free_vars(x, bound, out));
                }
                free_vars(&c.guard, bound, out);
                free_vars(&c.body, bound, out);
                for v in added {
                    bound.remove(&v);
                }
            }
        }
        Expr::Binary(segs) => {
            for s in segs {
                free_vars(&s.value, bound, out);
                s.spec
                    .exprs()
                    .into_iter()
                    .for_each(|x| free_vars(x, bound, out));
            }
        }
        Expr::Map { pairs, update } => {
            for (k, _, v) in pairs {
                free_vars(k, bound, out);
                free_vars(v, bound, out);
            }
            if let Some(u) = update {
                free_vars(u, bound, out);
            }
        }
        Expr::Try {
            arg,
            vars,
            body,
            evars,
            handler,
        } => {
            free_vars(arg, bound, out);
            let added: Vec<&String> = vars.iter().filter(|v| bound.insert((*v).clone())).collect();
            free_vars(body, bound, out);
            for v in added {
                bound.remove(v);
            }
            let added: Vec<&String> = evars
                .iter()
                .filter(|v| bound.insert((*v).clone()))
                .collect();
            free_vars(handler, bound, out);
            for v in added {
                bound.remove(v);
            }
        }
        Expr::Do(a, b) => {
            free_vars(a, bound, out);
            free_vars(b, bound, out);
        }
    }
}

pub(crate) fn pattern_vars(p: &Pattern, out: &mut Vec<String>) {
    match p {
        Pattern::Var(v) => out.push(v.clone()),
        Pattern::Lit(_) => {}
        Pattern::Alias(v, inner) => {
            out.push(v.clone());
            pattern_vars(inner, out);
        }
        Pattern::Tuple(ps) => ps.iter().for_each(|p| pattern_vars(p, out)),
        Pattern::Cons(h, t) => {
            pattern_vars(h, out);
            pattern_vars(t, out);
        }
        Pattern::Binary(segs) => segs.iter().for_each(|s| pattern_vars(&s.value, out)),
        Pattern::Map(pairs) => pairs.iter().for_each(|(_, p)| pattern_vars(p, out)),
    }
}

/// The functions that `e` calls and does not define.
pub(crate) fn free_funs(e: &Expr) -> Vec<FunName> {
    let mut edges = Vec::new();
    collect_edges(e, &mut edges, &mut HashSet::new());
    edges
        .into_iter()
        .filter_map(|e| match e {
            Edge::Local(f) => Some(f),
            _ => None,
        })
        .collect()
}

pub(crate) fn has_captures(fun: &Fun, letrec_bound: &HashSet<FunName>) -> bool {
    let mut bound: HashSet<String> = fun.params.iter().cloned().collect();
    let mut free = BTreeSet::new();
    free_vars(&fun.body, &mut bound, &mut free);
    !free.is_empty()
        || (!letrec_bound.is_empty()
            && free_funs(&fun.body)
                .iter()
                .any(|f| letrec_bound.contains(f)))
}

/// The variable for a closure that codegen makes, which the source does not name.
pub(crate) fn is_closure_var(name: &str) -> bool {
    name.starts_with("closure$")
}

/// The order of the captures on BEAM: `_1` is a number there, and numbers come
/// first. The closures that codegen makes come last.
fn capture_order(name: &String) -> (bool, u64, &str) {
    match name.strip_prefix('_').map(str::parse) {
        Some(Ok(number)) => (false, number, ""),
        _ => (is_closure_var(name), u64::MAX, name),
    }
}

impl<'ctx, 'p> Cg<'ctx, 'p> {
    /// The variables that the functions capture, and the letrec functions of
    /// `scope` that they call. A closure of such a function is a capture too.
    pub(crate) fn captures<'a>(
        &self,
        funs: impl Iterator<Item = &'a Fun>,
        scope: &Scope<'ctx>,
    ) -> (Vec<String>, Vec<(FunName, LetrecFun)>) {
        let mut vars: BTreeSet<String> = BTreeSet::new();
        let mut called: BTreeMap<FunName, LetrecFun> = BTreeMap::new();
        for fun in funs {
            let mut bound: HashSet<String> = fun.params.iter().cloned().collect();
            free_vars(&fun.body, &mut bound, &mut vars);
            if !scope.funs.is_empty() {
                called.extend(
                    free_funs(&fun.body)
                        .into_iter()
                        .filter_map(|f| scope.funs.get(&f).cloned().map(|lf| (f, lf))),
                );
            }
        }
        vars.extend(called.values().map(|lf| lf.closure.clone()));
        let mut vars: Vec<String> = vars.into_iter().collect();
        vars.sort_by(|a, b| capture_order(a).cmp(&capture_order(b)));
        (vars, called.into_iter().collect())
    }

    pub(crate) fn compile_apply(
        &self,
        f: FunctionValue<'ctx>,
        e: &Expr,
        scope: &mut Scope<'ctx>,
        tail: bool,
    ) -> CgResult<(CallSiteValue<'ctx>, bool)> {
        let Expr::Apply { target, args } = e else {
            unreachable!("the caller matches an apply");
        };
        let leave = |scope: &mut Scope<'ctx>| match tail {
            true => self.pop_frame(),
            false => self.clear_dead(e, scope),
        };
        match target {
            ApplyTarget::LocalFun(fname) => {
                if let Some(LetrecFun { index, closure }) = scope.funs.get(fname).cloned() {
                    let lf = self.lifted.borrow()[index];
                    let mut argv = self.eval_args(f, args, scope)?;
                    argv.push(self.read_var(scope, &closure)?.into());
                    leave(scope)?;
                    let call = self.call_compiled(lf, &argv, "call", tail)?;
                    Ok((call, true))
                } else {
                    let callee = self.local_fn(fname)?;
                    let may_raise = self
                        .raise_set
                        .contains(&(self.module_name.clone(), fname.clone()));
                    let argv = self.eval_args(f, args, scope)?;
                    leave(scope)?;
                    let call = self.call_compiled(callee, &argv, "call", false)?;
                    Ok((call, may_raise))
                }
            }
            ApplyTarget::Var(v) => {
                let argv = self.eval_args(f, args, scope)?;
                let fun_val = self.read_var(scope, v)?;
                leave(scope)?;
                let call = self.compile_apply_value(f, fun_val, &argv, args.len(), tail)?;
                Ok((call, true))
            }
        }
    }

    pub(crate) fn compile_apply_value(
        &self,
        f: FunctionValue<'ctx>,
        fun_val: IntValue<'ctx>,
        argv: &[BasicMetadataValueEnum<'ctx>],
        nargs: usize,
        tail: bool,
    ) -> CgResult<CallSiteValue<'ctx>> {
        let mut full_args = argv.to_vec();
        full_args.push(fun_val.into());

        let bad = self.ctx.append_basic_block(f, "badfun");
        let check_hdr = self.ctx.append_basic_block(f, "fun.hdr");
        let good = self.ctx.append_basic_block(f, "fun.call");

        let tag = self.tag_of(fun_val)?;
        let is_boxed = self
            .builder
            .build_int_compare(IntPredicate::EQ, tag, self.i64t.const_zero(), "is.boxed")
            .map_err(be)?;
        self.builder
            .build_conditional_branch(is_boxed, check_hdr, bad)
            .map_err(be)?;

        self.builder.position_at_end(check_hdr);
        let p = self
            .builder
            .build_int_to_ptr(fun_val, self.ptrt, "fun.ptr")
            .map_err(be)?;
        let header = self.load_word(p, 0)?;
        let masked = self
            .builder
            .build_and(header, self.i64t.const_int(0xffff, false), "hdr.ka")
            .map_err(be)?;
        let want = self.i64t.const_int(((nargs as u64) << 8) | KIND_FUN, false);
        let hdr_ok = self
            .builder
            .build_int_compare(IntPredicate::EQ, masked, want, "hdr.ok")
            .map_err(be)?;
        self.builder
            .build_conditional_branch(hdr_ok, good, bad)
            .map_err(be)?;

        self.builder.position_at_end(bad);
        {
            let mut packed = self.pack_args(&full_args)?;
            packed.push(self.i64t.const_int(nargs as u64, false).into());
            self.builder
                .build_call(
                    self.rt_fn("mana_rt_bad_fun", || self.c_fn_type(NREG + 1)),
                    &packed,
                    "",
                )
                .map_err(be)?;
            let target = self.unwind_target(f)?;
            self.builder
                .build_unconditional_branch(target)
                .map_err(be)?;
        }

        self.builder.position_at_end(good);
        let code = self.load_word(p, 1)?;
        let code_ptr = self
            .builder
            .build_int_to_ptr(code, self.ptrt, "code.ptr")
            .map_err(be)?;
        let packed = self.pack_args(&full_args)?;
        let call = self
            .builder
            .build_indirect_call(self.term_fn_type(nargs + 1), code_ptr, &packed, "apply")
            .map_err(be)?;
        call.set_call_convention(Self::TAILCC);
        if tail {
            self.mark_tail(call);
        }
        Ok(call)
    }

    pub(crate) fn make_closure(
        &self,
        code: FunctionValue<'ctx>,
        arity: usize,
        capture_names: &[String],
        scope: &Scope<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        let header = self.i64t.const_int(
            ((capture_names.len() as u64) << 16) | ((arity as u64) << 8) | KIND_FUN,
            false,
        );
        if capture_names.is_empty() {
            let sym = format!("mana_fun.{}", code.get_name().to_string_lossy());
            let g = match self.module.get_global(&sym) {
                Some(g) => g,
                None => {
                    let init = self.ctx.const_struct(
                        &[
                            header.into(),
                            code.as_global_value().as_pointer_value().into(),
                        ],
                        false,
                    );
                    let g = self.module.add_global(init.get_type(), None, &sym);
                    g.set_initializer(&init);
                    g.set_constant(true);
                    g.set_alignment(8);
                    share(g);
                    g
                }
            };
            return self
                .builder
                .build_ptr_to_int(g.as_pointer_value(), self.i64t, "fun.static")
                .map_err(be);
        }
        let p = self.alloc_words(2 + capture_names.len() as u64)?;
        self.store_word(p, 0, header)?;
        let code_int = self
            .builder
            .build_ptr_to_int(
                code.as_global_value().as_pointer_value(),
                self.i64t,
                "code.addr",
            )
            .map_err(be)?;
        self.store_word(p, 1, code_int)?;
        for (i, name) in capture_names.iter().enumerate() {
            let v = self
                .read_var(scope, name)
                .map_err(|e| format!("{} (captured by fun)", e))?;
            self.store_word(p, 2 + i as u64, v)?;
        }
        self.builder
            .build_ptr_to_int(p, self.i64t, "fun")
            .map_err(be)
    }

    pub(crate) fn external_fun(
        &self,
        shim: FunctionValue<'ctx>,
        module: &str,
        fun: &FunName,
    ) -> CgResult<IntValue<'ctx>> {
        let sym = format!("mana_xfun.{}", mangle(module, fun));
        let g = match self.module.get_global(&sym) {
            Some(g) => g,
            None => {
                let header = FUN_EXTERNAL | (2 << 16) | ((fun.arity as u64) << 8) | KIND_FUN;
                let atom = |name: &str| {
                    self.atom_global(name)
                        .as_pointer_value()
                        .const_to_int(self.i64t)
                        .const_add(self.i64t.const_int(TAG_ATOM, false))
                };
                let init = self.ctx.const_struct(
                    &[
                        self.i64t.const_int(header, false).into(),
                        shim.as_global_value().as_pointer_value().into(),
                        atom(module).into(),
                        atom(&fun.name).into(),
                    ],
                    false,
                );
                let g = self.module.add_global(init.get_type(), None, &sym);
                g.set_initializer(&init);
                g.set_constant(true);
                g.set_alignment(8);
                share(g);
                g
            }
        };
        self.builder
            .build_ptr_to_int(g.as_pointer_value(), self.i64t, "fun.external")
            .map_err(be)
    }

    pub(crate) fn declare_lift(&self, hint: &str, arity: usize) -> usize {
        let n = self.lift_counter.get();
        self.lift_counter.set(n + 1);
        let name = format!(
            "mn_{}.l{}.{}",
            sanitize(&self.module_name),
            n,
            sanitize(hint)
        );
        let f = self.declare_compiled(&name, arity + 1);
        f.set_linkage(Linkage::Internal);
        let mut lifted = self.lifted.borrow_mut();
        lifted.push(f);
        lifted.len() - 1
    }

    pub(crate) fn bind_letrec(
        &self,
        _f: FunctionValue<'ctx>,
        defs: &[(FunName, Fun)],
        scope: &Scope<'ctx>,
    ) -> CgResult<Scope<'ctx>> {
        let mut defs = defs.to_vec();
        thread_zip_loops(&mut defs)?;
        let indices: Vec<usize> = defs
            .iter()
            .map(|(fname, fun)| {
                self.declare_lift(&format!("{}_{}", fname.name, fname.arity), fun.params.len())
            })
            .collect();
        self.letrec_funs
            .borrow_mut()
            .extend(defs.iter().map(|(fname, _)| fname.clone()));

        // The group shadows functions of the same name around it.
        let mut outer = scope.clone();
        for (fname, _) in &defs {
            outer.funs.remove(fname);
        }
        let (captures, mut funs) = self.captures(defs.iter().map(|(_, fun)| fun), &outer);
        let closure = format!("closure${}", indices[0]);
        funs.extend(defs.iter().zip(&indices).map(|((fname, _), &index)| {
            let closure = closure.clone();
            (fname.clone(), LetrecFun { index, closure })
        }));

        let first = self.lifted.borrow()[indices[0]];
        let term = self.make_closure(first, defs[0].1.params.len(), &captures, scope)?;
        let slot = self.spill(term)?;

        for ((_, fun), &f_index) in defs.iter().zip(&indices) {
            self.pending.borrow_mut().push(Lift {
                f_index,
                params: fun.params.clone(),
                captures: captures.clone(),
                own_closure: Some(closure.clone()),
                funs: funs.clone(),
                body: fun.body.clone(),
            });
        }

        let mut inner = scope.clone();
        inner.vars.insert(closure, Binding::Slot(slot));
        inner.funs.extend(funs);
        Ok(inner)
    }

    pub(crate) fn fun_shim(
        &self,
        module: Option<&str>,
        fname: &FunName,
    ) -> CgResult<FunctionValue<'ctx>> {
        let target_mod = module.unwrap_or(&self.module_name);
        let sym = format!("{}.shim", mangle(target_mod, fname));
        if let Some(existing) = self.module.get_function(&sym) {
            return Ok(existing);
        }
        if module.is_some()
            && !is_bif(target_mod, &fname.name, fname.arity)
            && self.is_missing(target_mod, &fname.name, fname.arity)
        {
            let shim = self.declare_compiled(&sym, fname.arity + 1);
            share(shim.as_global_value());
            let saved_bb = self.builder.get_insert_block();
            let msg = format!(
                "fun {}:{}/{} is not compiled",
                target_mod, fname.name, fname.arity
            );
            self.emit_unsupported_stub(shim, &msg)?;
            if let Some(bb) = saved_bb {
                self.builder.position_at_end(bb);
            }
            return Ok(shim);
        }
        let shim = self.declare_compiled(&sym, fname.arity + 1);
        share(shim.as_global_value());

        if module.is_some()
            && (is_bif(target_mod, &fname.name, fname.arity) || is_native_module(target_mod))
        {
            let params: Vec<String> = (0..fname.arity).map(|i| format!("_bifshim{}", i)).collect();
            let body = Expr::Call {
                module: target_mod.to_string(),
                name: fname.name.clone(),
                args: params.iter().map(|p| Expr::Var(p.clone())).collect(),
            };
            let saved_bb = self.builder.get_insert_block();
            let saved_ctx = self.cur_ctx.get();
            let saved_handlers = std::mem::take(&mut *self.handlers.borrow_mut());
            let saved_prop = self.propagate_bb.get();
            let saved_frame = self.cur_frame.get();
            let saved_slots = self.var_slots.borrow().clone();
            let saved_next = self.next_slot.get();
            let saved_alloca = self.frame_alloca.get();
            let saved_peak = self.peak_slot.get();
            let saved_used = self.used_slot.get();
            let saved_filled = self.filled_slots.take();
            let saved_memset = self.frame_memset.get();
            let saved_len_store = self.frame_len_store.get();
            let saved_skip = self.frame_skip.get();
            let saved_fun = self.cur_fun.take();

            let entry = self.ctx.append_basic_block(shim, "entry");
            self.builder.position_at_end(entry);
            self.cur_ctx
                .set(Some(shim.get_nth_param(0).unwrap().into_pointer_value()));
            self.propagate_bb.set(None);
            self.setup_frame(&body, &params, &[])?;
            let mut scope = Scope::default();
            for (i, p) in params.iter().enumerate() {
                let v = self.param_at(shim, i, fname.arity + 1)?;
                self.bind_var(&mut scope, p, v)?;
            }
            let r = self.compile_tail(shim, &body, &mut scope);
            self.patch_frame();

            *self.handlers.borrow_mut() = saved_handlers;
            self.propagate_bb.set(saved_prop);
            self.cur_ctx.set(saved_ctx);
            self.cur_frame.set(saved_frame);
            *self.var_slots.borrow_mut() = saved_slots;
            self.next_slot.set(saved_next);
            self.frame_alloca.set(saved_alloca);
            self.peak_slot.set(saved_peak);
            self.used_slot.set(saved_used);
            self.filled_slots.replace(saved_filled);
            self.frame_memset.set(saved_memset);
            self.frame_len_store.set(saved_len_store);
            self.frame_skip.set(saved_skip);
            self.cur_fun.replace(saved_fun);
            if let Err(e) = r {
                let msg = format!("fun {}:{}/{}: {}", target_mod, fname.name, fname.arity, e);
                self.warn(format!("{} stubbed", msg));
                self.emit_unsupported_stub(shim, &msg)?;
            }
            if let Some(bb) = saved_bb {
                self.builder.position_at_end(bb);
            }
            return Ok(shim);
        }

        let target = if module.is_none() || module == Some(self.module_name.as_str()) {
            self.local_fn(fname)?
        } else {
            self.remote_fn(target_mod, &fname.name, fname.arity)
        };

        let saved = self.builder.get_insert_block();
        let bb = self.ctx.append_basic_block(shim, "entry");
        self.builder.position_at_end(bb);
        let mut argv: Vec<BasicMetadataValueEnum> = vec![shim.get_nth_param(0).unwrap().into()];
        for i in 0..fname.arity {
            argv.push(self.param_at(shim, i, fname.arity + 1)?.into());
        }
        let call = self.call_compiled(target, &argv, "fwd", true)?;
        let v = call_result(call)?;
        self.builder.build_return(Some(&v)).map_err(be)?;
        if let Some(bb) = saved {
            self.builder.position_at_end(bb);
        }
        Ok(shim)
    }
}
