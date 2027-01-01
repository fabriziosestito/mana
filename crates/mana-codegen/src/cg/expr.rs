use crate::*;

impl<'ctx, 'p> Cg<'ctx, 'p> {
    pub(crate) fn compile_tail(
        &self,
        f: FunctionValue<'ctx>,
        e: &Expr,
        scope: &mut Scope<'ctx>,
    ) -> CgResult<()> {
        match e {
            Expr::Let { vars, arg, body } => {
                self.bind_let(f, vars, arg, scope)?;
                self.compile_tail(f, body, scope)
            }
            Expr::LetRec { defs, body } => {
                let (group, inner_body) = flatten_letrec(defs, body);
                let mut inner = self.bind_letrec(f, &group, scope)?;
                self.compile_tail(f, inner_body, &mut inner)
            }
            Expr::Do(first, then) => {
                let wm = self.next_slot.get();
                self.compile_value(f, first, scope)?;
                self.next_slot.set(wm);
                self.compile_tail(f, then, scope)
            }
            Expr::Case { arg, clauses } => {
                let vals = self.compile_case_arg(f, arg, clauses, scope)?;
                self.compile_case(f, &vals, clauses, scope, None)
            }
            Expr::Try {
                arg,
                vars,
                body,
                evars,
                handler,
            } => {
                if vars.len() != 1 {
                    return Err("multi-value try is not supported".into());
                }
                let hbb = self.ctx.append_basic_block(f, "catch");
                self.handlers.borrow_mut().push(hbb);
                let mut filled = self.filled_slots.borrow().clone();
                let v = self.compile_value(f, arg, scope);
                self.handlers.borrow_mut().pop();
                let v = v?;
                let mut hscope = scope.clone();
                filled.extend(self.filled_slots.borrow().iter());
                self.bind_var(scope, &vars[0], v)?;
                self.compile_tail(f, body, scope)?;
                self.filled_slots.replace(filled);

                self.builder.position_at_end(hbb);
                let ctx = self.ctx_val();
                let class = self.mem_load(ctx, CTX_EXC_CLASS, MemKind::Ctx)?;
                let reason = self.mem_load(ctx, CTX_EXC_REASON, MemKind::Ctx)?;
                self.bind_try_evars(&mut hscope, evars, class, reason, handler)?;
                self.compile_tail(f, handler, &mut hscope)
            }
            Expr::Apply { .. } => {
                let (call, _) = self.compile_apply(f, e, scope, true)?;
                self.mark_tail(call);
                let v = call_result(call)?;
                self.builder.build_return(Some(&v)).map_err(be)?;
                Ok(())
            }
            Expr::Call { module, name, args }
                if !is_bif(module, name, args.len()) && !is_native_module(module) =>
            {
                if self.is_missing(module, name, args.len()) {
                    let v = self.compile_missing_call(f, module, name, args, scope)?;
                    return self.emit_ret(v);
                }
                let callee = self.remote_fn(module, name, args.len());
                let argv = self.eval_args(f, args, scope)?;
                self.pop_frame()?;
                let call = self.call_compiled(callee, &argv, "tail", true)?;
                let v = call_result(call)?;
                self.builder.build_return(Some(&v)).map_err(be)?;
                Ok(())
            }
            Expr::PrimOp { name, args } if name == "raw_raise" => {
                let v = self.compile_raw_raise(f, args, scope)?;
                self.pop_frame()?;
                self.builder.build_return(Some(&v)).map_err(be)?;
                Ok(())
            }
            Expr::PrimOp { name, args } if is_raise(name) => {
                self.compile_raise(f, name, args, scope)?;
                self.builder.build_unreachable().map_err(be)?;
                Ok(())
            }
            Expr::CallDyn { module, name, args } => {
                let rooted = self.eval_dyn_call(f, module, name, args, scope)?;
                let arity = self.i64t.const_int(args.len() as u64, false);
                let code = self
                    .builder
                    .build_call(
                        self.rt_fn("mana_rt_export_code", || {
                            let int = BasicMetadataTypeEnum::IntType(self.i64t);
                            self.i64t.fn_type(&[int, int, int], false)
                        }),
                        &[
                            self.rooted_get(&rooted[0])?.into(),
                            self.rooted_get(&rooted[1])?.into(),
                            arity.into(),
                        ],
                        "export.code",
                    )
                    .map_err(be)?;
                let miss = self.branch_to_code(f, call_result(code)?.into_int_value(), || {
                    let mut argv = vec![self.ctx_val().into()];
                    for r in &rooted[2..] {
                        argv.push(self.rooted_get(r)?.into());
                    }
                    argv.push(self.nil().into());
                    self.pack_args(&argv)
                })?;
                self.builder.position_at_end(miss);
                let v = self.call_apply3(&rooted, || Ok(()))?;
                self.emit_ret(v)
            }
            Expr::Call { module, name, args }
                if module == "erlang" && name == "apply" && matches!(args.len(), 2 | 3) =>
            {
                let (find, slow) = match args.len() {
                    2 => ("mana_rt_apply_fun_code", "mana_rt_apply_fun"),
                    _ => ("mana_rt_apply3_code", "mana_rt_apply3"),
                };
                let argv = self.eval_args(f, args, scope)?;
                let call = |name: &str| -> CgResult<IntValue<'ctx>> {
                    let callee = self.rt_fn(name, || self.c_fn_type(args.len()));
                    let call = self.builder.build_call(callee, &argv, name).map_err(be)?;
                    Ok(call_result(call)?.into_int_value())
                };
                let miss = self.branch_to_code(f, call(find)?, || {
                    let ctx = self.ctx_val();
                    let spill = self.mem_load(ctx, CTX_ARGV_SPILL, MemKind::Ctx)?;
                    let spill = self
                        .builder
                        .build_int_to_ptr(spill, self.ptrt, "spill")
                        .map_err(be)?;
                    let mut argv = vec![ctx.into()];
                    for i in 0..NREG as u64 {
                        argv.push(self.load_word(spill, ARGV_REGS + i)?.into());
                    }
                    Ok(argv)
                })?;
                self.builder.position_at_end(miss);
                let v = call(slow)?;
                self.emit_ret(v)
            }
            _ => {
                let v = self.compile_value(f, e, scope)?;
                self.emit_ret(v)
            }
        }
    }

    /// Emits a tail call of `code` with the packed arguments that `args` builds.
    /// Returns the block to run if `code` is 0.
    fn branch_to_code(
        &self,
        f: FunctionValue<'ctx>,
        code: IntValue<'ctx>,
        args: impl FnOnce() -> CgResult<Vec<BasicMetadataValueEnum<'ctx>>>,
    ) -> CgResult<BasicBlock<'ctx>> {
        let hit = self.ctx.append_basic_block(f, "dyn.hit");
        let miss = self.ctx.append_basic_block(f, "dyn.miss");
        let found = self
            .builder
            .build_int_compare(IntPredicate::NE, code, self.i64t.const_zero(), "found")
            .map_err(be)?;
        self.builder
            .build_conditional_branch(found, hit, miss)
            .map_err(be)?;
        self.builder.position_at_end(hit);
        let packed = args()?;
        let code = self
            .builder
            .build_int_to_ptr(code, self.ptrt, "code.ptr")
            .map_err(be)?;
        self.pop_frame()?;
        let call = self
            .builder
            .build_indirect_call(self.term_fn_type(0), code, &packed, "dyn.tail")
            .map_err(be)?;
        call.set_call_convention(Self::TAILCC);
        self.mark_tail(call);
        let v = call_result(call)?;
        self.builder.build_return(Some(&v)).map_err(be)?;
        Ok(miss)
    }

    fn eval_dyn_call(
        &self,
        f: FunctionValue<'ctx>,
        module: &Expr,
        name: &Expr,
        args: &[Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<Vec<Rooted<'ctx>>> {
        let children: Vec<&Expr> = [module, name].into_iter().chain(args).collect();
        self.eval_all_rooted(f, &children, scope)
    }

    /// `rooted` holds the module, the function, and the arguments. The caller
    /// checks the result. `leave` runs when the call needs no slot any more.
    fn call_apply3(
        &self,
        rooted: &[Rooted<'ctx>],
        leave: impl FnOnce() -> CgResult<()>,
    ) -> CgResult<IntValue<'ctx>> {
        let list = self.build_list_from_rooted(&rooted[2..])?;
        let m = self.rooted_get(&rooted[0])?;
        let fa = self.rooted_get(&rooted[1])?;
        leave()?;
        let call = self
            .builder
            .build_call(
                self.rt_fn("mana_rt_apply3", || self.c_fn_type(3)),
                &[self.ctx_val().into(), m.into(), fa.into(), list.into()],
                "dyncall",
            )
            .map_err(be)?;
        Ok(call_result(call)?.into_int_value())
    }

    pub(crate) fn compile_value(
        &self,
        f: FunctionValue<'ctx>,
        e: &Expr,
        scope: &mut Scope<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        match e {
            Expr::Var(v) => self.read_var(scope, v),
            Expr::Lit(l) => self.compile_literal(l),
            Expr::Tuple(items) => {
                if let Some(c) = self.const_term(f, e)? {
                    return Ok(c);
                }
                let refs: Vec<&Expr> = items.iter().collect();
                let slots = self.eval_all_rooted(f, &refs, scope)?;
                let p = self.alloc_words(1 + slots.len() as u64)?;
                let header = self
                    .i64t
                    .const_int(((slots.len() as u64) << 8) | KIND_TUPLE, false);
                self.store_word(p, 0, header)?;
                for (i, s) in slots.iter().enumerate() {
                    let v = self.rooted_get(s)?;
                    self.store_word(p, 1 + i as u64, v)?;
                }
                self.builder
                    .build_ptr_to_int(p, self.i64t, "tuple")
                    .map_err(be)
            }
            Expr::Cons(h, t) => {
                if let Some(c) = self.const_term(f, e)? {
                    return Ok(c);
                }
                let slots = self.eval_all_rooted(f, &[h.as_ref(), t.as_ref()], scope)?;
                let p = self.alloc_words_kind(2, true)?;
                for (i, s) in slots.iter().enumerate() {
                    let v = self.rooted_get(s)?;
                    self.store_word(p, i as u64, v)?;
                }
                let as_int = self
                    .builder
                    .build_ptr_to_int(p, self.i64t, "cons.addr")
                    .map_err(be)?;
                self.builder
                    .build_or(as_int, self.i64t.const_int(TAG_CONS, false), "cons")
                    .map_err(be)
            }
            Expr::Fun(fun) => {
                let (captures, funs) = self.captures(std::iter::once(&**fun), scope);
                let lifted = self.declare_lift("fun", fun.params.len());
                self.pending.borrow_mut().push(Lift {
                    f_index: lifted,
                    params: fun.params.clone(),
                    captures: captures.clone(),
                    own_closure: None,
                    funs,
                    body: fun.body.clone(),
                });
                let fv = self.lifted.borrow()[lifted];
                self.note_fun(fv, fun.name.as_deref(), fun.params.len(), &captures);
                self.make_closure(fv, fun.params.len(), &captures, scope)
            }
            Expr::FunRef { module, fun } => {
                if module.is_none() && scope.funs.contains_key(fun) {
                    // The closure of the group runs the first function of it.
                    let params: Vec<String> =
                        (0..fun.arity).map(|i| format!("_letrec{}", i)).collect();
                    let call = Expr::Apply {
                        target: ApplyTarget::LocalFun(fun.clone()),
                        args: params.iter().cloned().map(Expr::Var).collect(),
                    };
                    let value = Expr::Fun(Box::new(Fun {
                        name: None,
                        params,
                        body: call,
                    }));
                    return self.compile_value(f, &value, scope);
                }
                let shim = self.fun_shim(module.as_deref(), fun)?;
                match module {
                    Some(m) => self.external_fun(shim, m, fun),
                    None => {
                        self.note_fun(shim, Some(&fun.name), fun.arity, &[]);
                        self.make_closure(shim, fun.arity, &[], scope)
                    }
                }
            }
            Expr::Let { vars, arg, body } => {
                self.bind_let(f, vars, arg, scope)?;
                self.compile_value(f, body, scope)
            }
            Expr::LetRec { defs, body } => {
                let (group, inner_body) = flatten_letrec(defs, body);
                let mut inner = self.bind_letrec(f, &group, scope)?;
                self.compile_value(f, inner_body, &mut inner)
            }
            Expr::Do(first, then) => {
                let wm = self.next_slot.get();
                self.compile_value(f, first, scope)?;
                self.next_slot.set(wm);
                self.compile_value(f, then, scope)
            }
            Expr::Try {
                arg,
                vars,
                body,
                evars,
                handler,
            } => {
                if vars.len() != 1 {
                    return Err("multi-value try is not supported".into());
                }
                let hbb = self.ctx.append_basic_block(f, "catch");
                let merge = self.ctx.append_basic_block(f, "try.merge");

                self.handlers.borrow_mut().push(hbb);
                let mut filled = self.filled_slots.borrow().clone();
                let v = self.compile_value(f, arg, scope);
                self.handlers.borrow_mut().pop();
                let v = v?;
                let mut hscope = scope.clone();
                filled.extend(self.filled_slots.borrow().iter());
                self.bind_var(scope, &vars[0], v)?;
                let bv = self.compile_value(f, body, scope)?;
                let mut end = self.filled_slots.replace(filled);
                let body_end = self.builder.get_insert_block().unwrap();
                self.builder.build_unconditional_branch(merge).map_err(be)?;

                self.builder.position_at_end(hbb);
                let ctx = self.ctx_val();
                let class = self.mem_load(ctx, CTX_EXC_CLASS, MemKind::Ctx)?;
                let reason = self.mem_load(ctx, CTX_EXC_REASON, MemKind::Ctx)?;
                self.bind_try_evars(&mut hscope, evars, class, reason, handler)?;
                let hv = self.compile_value(f, handler, &mut hscope)?;
                self.filled_slots.borrow_mut().append(&mut end);
                let handler_end = self.builder.get_insert_block().unwrap();
                self.builder.build_unconditional_branch(merge).map_err(be)?;

                self.builder.position_at_end(merge);
                let phi = self.builder.build_phi(self.i64t, "try.val").map_err(be)?;
                phi.add_incoming(&[(&bv, body_end), (&hv, handler_end)]);
                Ok(phi.as_basic_value().into_int_value())
            }
            Expr::Apply { .. } => {
                let (call, may_raise) = self.compile_apply(f, e, scope, false)?;
                let v = call_result(call)?.into_int_value();
                if may_raise {
                    self.check_exc(f, v)
                } else {
                    Ok(v)
                }
            }
            Expr::Call { module, name, args } => {
                if let Some(nf) = native_fn(module, name, args.len()) {
                    let callee = self.rt_fn(&nf.symbol, || self.c_fn_type(args.len()));
                    let argv = self.eval_args(f, args, scope)?;
                    let call = self
                        .builder
                        .build_call(callee, &argv, "native")
                        .map_err(be)?;
                    let v = call_result(call)?.into_int_value();
                    if nf.may_raise {
                        self.check_exc(f, v)
                    } else {
                        Ok(v)
                    }
                } else if is_native_module(module) {
                    self.warn(format!(
                        "{}: the package of {module} has no function {name}/{}",
                        self.module_name,
                        args.len()
                    ));
                    self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
                    self.emit_raise(f, self.atom_term("error")?, self.atom_term("undef")?)?;
                    Ok(self.i64t.get_undef())
                } else if is_bif(module, name, args.len()) {
                    self.compile_bif(f, module, name, args, scope)
                } else if self.is_missing(module, name, args.len()) {
                    self.compile_missing_call(f, module, name, args, scope)
                } else {
                    let callee = self.remote_fn(module, name, args.len());
                    let may_raise = self.raise_set.contains(&(
                        module.clone(),
                        FunName {
                            name: name.clone(),
                            arity: args.len(),
                        },
                    ));
                    let argv = self.eval_args(f, args, scope)?;
                    self.clear_dead(e, scope)?;
                    let call = self.call_compiled(callee, &argv, "call", false)?;
                    let v = call_result(call)?.into_int_value();
                    if may_raise {
                        self.check_exc(f, v)
                    } else {
                        Ok(v)
                    }
                }
            }
            Expr::PrimOp { name, args } if name == "raw_raise" => {
                self.compile_raw_raise(f, args, scope)
            }
            Expr::PrimOp { name, args } if is_raise(name) => {
                self.compile_raise(f, name, args, scope)?;
                Ok(self.i64t.get_undef())
            }
            Expr::PrimOp { name, args } if name == "remove_message" && args.is_empty() => {
                self.builder
                    .build_call(
                        self.rt_p_void("mana_rt_recv_remove"),
                        &[self.ctx_val().into()],
                        "",
                    )
                    .map_err(be)?;
                Ok(self.nil())
            }
            Expr::PrimOp { name, args } if name == "recv_start" && args.len() == 1 => {
                let key = self.compile_value(f, &args[0], scope)?;
                self.builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_recv_start"),
                        &[self.ctx_val().into(), key.into()],
                        "",
                    )
                    .map_err(be)?;
                Ok(self.nil())
            }
            Expr::PrimOp { name, args } if name == "recv_next" && args.is_empty() => {
                self.builder
                    .build_call(
                        self.rt_p_void("mana_rt_recv_next"),
                        &[self.ctx_val().into()],
                        "",
                    )
                    .map_err(be)?;
                Ok(self.nil())
            }
            Expr::PrimOp { name, args } if name == "recv_wait_timeout" && args.len() == 1 => {
                let t = self.compile_value(f, &args[0], scope)?;
                self.clear_dead(e, scope)?;
                let call = self
                    .builder
                    .build_call(
                        self.rt_recv_wait(),
                        &[self.ctx_val().into(), t.into()],
                        "recv.wait",
                    )
                    .map_err(be)?;
                let timed_out = call_result(call)?.into_int_value();
                let timed_out = if valid_timeout(args) {
                    timed_out
                } else {
                    self.check_exc(f, timed_out)?
                };
                let c = self
                    .builder
                    .build_int_compare(
                        IntPredicate::EQ,
                        timed_out,
                        self.i64t.const_int(1, false),
                        "timedout",
                    )
                    .map_err(be)?;
                let tr = self.atom_term("true")?;
                let fa = self.atom_term("false")?;
                Ok(self
                    .builder
                    .build_select(c, tr, fa, "waited")
                    .map_err(be)?
                    .into_int_value())
            }
            Expr::CallDyn { module, name, args } => {
                let free = self.next_slot.get();
                let rooted = self.eval_dyn_call(f, module, name, args, scope)?;
                let v = self.call_apply3(&rooted, || {
                    self.next_slot.set(free);
                    self.clear_dead(e, scope)
                })?;
                self.check_exc(f, v)
            }
            Expr::PrimOp { name, args } if name == "build_stacktrace" && args.len() == 1 => {
                let caught = self.compile_value(f, &args[0], scope)?;
                self.call_runtime(f, "mana_rt_caught_stacktrace", &[caught])
            }
            // The writable-binary accumulator seed for <<acc/binary, ...>>
            // append loops (for example Base.decode64). The argument is only a
            // capacity hint.
            Expr::PrimOp { name, .. } if name == "bs_init_writable" => self.static_binary(&[]),
            Expr::PrimOp { name, .. } => Err(format!("unsupported primop {}", name)),
            Expr::Case { arg, clauses } => {
                let vals = self.compile_case_arg(f, arg, clauses, scope)?;
                let merge = self.ctx.append_basic_block(f, "case.merge");
                let mut incoming: Vec<(Vec<IntValue<'ctx>>, BasicBlock<'ctx>)> = Vec::new();
                self.compile_case(f, &vals, clauses, scope, Some((merge, &mut incoming, 1)))?;
                self.builder.position_at_end(merge);
                let phi = self.builder.build_phi(self.i64t, "case.val").map_err(be)?;
                for (v, bb) in &incoming {
                    phi.add_incoming(&[(&v[0], *bb)]);
                }
                Ok(phi.as_basic_value().into_int_value())
            }
            Expr::Values(_) => Err("multi-value expression outside let/case".into()),
            Expr::Binary(segs) => self.compile_binary_construct(f, segs, scope),
            Expr::Map { pairs, update } => match update {
                None => {
                    if let Some(c) = self.const_term(f, e)? {
                        return Ok(c);
                    }
                    if let Some(map) = self.large_literal_map(f, pairs, scope)? {
                        return Ok(map);
                    }
                    let flat =
                        flat_literal_keys(pairs).filter(|(_, keys)| keys.len() <= MAP_FLAT_MAX);
                    if let Some((keys, sorted)) = flat {
                        let m2 = sorted.len();
                        let children: Vec<&Expr> = pairs.iter().map(|(_, _, v)| v).collect();
                        let slots = self.eval_all_rooted(f, &children, scope)?;
                        let p = self.alloc_words(1 + 2 * m2 as u64)?;
                        let header = self.i64t.const_int(((m2 as u64) << 8) | KIND_MAP, false);
                        self.store_word(p, 0, header)?;
                        for (i, l) in sorted.iter().enumerate() {
                            let k = self.compile_literal(l)?;
                            self.store_word(p, 1 + i as u64, k)?;
                        }
                        for (i, l) in keys.iter().enumerate() {
                            let at = sorted
                                .binary_search_by(|s| lit_key_ord(s, l))
                                .expect("literal key in sorted set");
                            let v = self.rooted_get(&slots[i])?;
                            self.store_word(p, 1 + (m2 + at) as u64, v)?;
                        }
                        let raw = self
                            .builder
                            .build_ptr_to_int(p, self.i64t, "map.raw")
                            .map_err(be)?;
                        return Ok(raw);
                    }
                    let n = pairs.len();
                    let mut children: Vec<&Expr> = Vec::with_capacity(2 * n);
                    for (k, _, v) in pairs {
                        children.push(k);
                        children.push(v);
                    }
                    let slots = self.eval_all_rooted(f, &children, scope)?;
                    let p = self.alloc_words(1 + 2 * n as u64)?;
                    let header = self.i64t.const_int(((n as u64) << 8) | KIND_MAP, false);
                    self.store_word(p, 0, header)?;
                    for i in 0..n {
                        let k = self.rooted_get(&slots[2 * i])?;
                        self.store_word(p, 1 + i as u64, k)?;
                        let v = self.rooted_get(&slots[2 * i + 1])?;
                        self.store_word(p, 1 + (n + i) as u64, v)?;
                    }
                    let raw = self
                        .builder
                        .build_ptr_to_int(p, self.i64t, "map.raw")
                        .map_err(be)?;
                    let call = self
                        .builder
                        .build_call(
                            self.rt_fn("mana_rt_map_norm", || {
                                self.i64t.fn_type(
                                    &[
                                        BasicMetadataTypeEnum::PointerType(self.ptrt),
                                        BasicMetadataTypeEnum::IntType(self.i64t),
                                    ],
                                    false,
                                )
                            }),
                            &[self.ctx_val().into(), raw.into()],
                            "map",
                        )
                        .map_err(be)?;
                    Ok(call_result(call)?.into_int_value())
                }
                Some(base) => {
                    let mut acc = self.compile_value(f, base, scope)?;
                    for (k, assoc, v) in pairs {
                        let wm = self.next_slot.get();
                        let acc_slot = if self.framed() {
                            Some(self.spill(acc)?)
                        } else {
                            None
                        };
                        let kv = self.eval_siblings(f, &[k, v], scope)?;
                        let acc2 = match acc_slot {
                            Some(s) => self.reload(s)?,
                            None => acc,
                        };
                        let helper = match assoc {
                            MapAssoc::Assoc => "mana_rt_map_put",
                            MapAssoc::Exact => "mana_rt_map_update_exact",
                        };
                        let callee = self.rt_fn(helper, || {
                            self.i64t.fn_type(
                                &[
                                    BasicMetadataTypeEnum::PointerType(self.ptrt),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                ],
                                false,
                            )
                        });
                        let call = self
                            .builder
                            .build_call(
                                callee,
                                &[
                                    self.ctx_val().into(),
                                    kv[0].into(),
                                    kv[1].into(),
                                    acc2.into(),
                                ],
                                "mup",
                            )
                            .map_err(be)?;
                        let r = call_result(call)?.into_int_value();
                        acc = self.check_exc(f, r)?;
                        self.next_slot.set(wm);
                    }
                    Ok(acc)
                }
            },
        }
    }

    pub(crate) fn eval_siblings(
        &self,
        f: FunctionValue<'ctx>,
        exprs: &[&Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<Vec<IntValue<'ctx>>> {
        let mut gc_after = vec![false; exprs.len()];
        let mut acc = false;
        for i in (0..exprs.len()).rev() {
            gc_after[i] = acc;
            acc = acc || self.expr_gc(exprs[i]);
        }
        enum Held<'ctx> {
            Val(IntValue<'ctx>),
            Slot(u64),
        }
        let wm = self.next_slot.get();
        let mut held = Vec::with_capacity(exprs.len());
        for (i, e) in exprs.iter().enumerate() {
            if gc_after[i] && self.framed() {
                if let Expr::Var(name) = e {
                    if let Some(Binding::Slot(idx)) = scope.vars.get(name.as_str()) {
                        held.push(Held::Slot(*idx));
                        continue;
                    }
                }
                if matches!(
                    e,
                    Expr::Lit(Literal::Int(_) | Literal::Atom(_) | Literal::Nil)
                ) {
                    held.push(Held::Val(self.compile_value(f, e, scope)?));
                    continue;
                }
                let v = self.compile_value(f, e, scope)?;
                held.push(Held::Slot(self.spill(v)?));
            } else {
                let v = self.compile_value(f, e, scope)?;
                held.push(Held::Val(v));
            }
        }
        let out = held
            .into_iter()
            .map(|h| match h {
                Held::Val(v) => Ok(v),
                Held::Slot(s) => self.reload(s),
            })
            .collect();
        self.next_slot.set(wm);
        out
    }

    pub(crate) fn eval_all_rooted(
        &self,
        f: FunctionValue<'ctx>,
        exprs: &[&Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<Vec<Rooted<'ctx>>> {
        exprs
            .iter()
            .map(|e| {
                if let Expr::Var(name) = e {
                    if let Some(Binding::Slot(idx)) = scope.vars.get(name.as_str()) {
                        return Ok(Rooted::Slot(*idx));
                    }
                }
                if matches!(
                    e,
                    Expr::Lit(Literal::Int(_) | Literal::Atom(_) | Literal::Nil)
                ) {
                    return Ok(Rooted::Val(self.compile_value(f, e, scope)?));
                }
                let v = self.compile_value(f, e, scope)?;
                if self.framed() {
                    Ok(Rooted::Slot(self.spill(v)?))
                } else {
                    Ok(Rooted::Val(v))
                }
            })
            .collect()
    }

    pub(crate) fn rooted_get(&self, r: &Rooted<'ctx>) -> CgResult<IntValue<'ctx>> {
        match r {
            Rooted::Slot(idx) => self.reload(*idx),
            Rooted::Val(v) => Ok(*v),
        }
    }

    pub(crate) fn eval_args(
        &self,
        f: FunctionValue<'ctx>,
        args: &[Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<Vec<BasicMetadataValueEnum<'ctx>>> {
        let vals = self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
        let mut argv: Vec<BasicMetadataValueEnum> = vec![self.ctx_val().into()];
        argv.extend(vals.iter().map(|v| BasicMetadataValueEnum::from(*v)));
        Ok(argv)
    }
}
