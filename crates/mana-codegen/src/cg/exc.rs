use crate::*;

impl<'ctx, 'p> Cg<'ctx, 'p> {
    pub(crate) fn sentinel(&self) -> IntValue<'ctx> {
        self.i64t.const_int(EXC_SENTINEL, false)
    }

    pub(crate) fn unwind_target(&self, f: FunctionValue<'ctx>) -> CgResult<BasicBlock<'ctx>> {
        if let Some(h) = self.handlers.borrow().last() {
            return Ok(*h);
        }
        if let Some(bb) = self.propagate_bb.get() {
            return Ok(bb);
        }
        let saved = self.builder.get_insert_block();
        let bb = self.ctx.append_basic_block(f, "unwind");
        self.builder.position_at_end(bb);
        self.pop_frame()?;
        self.builder
            .build_return(Some(&self.sentinel()))
            .map_err(be)?;
        if let Some(s) = saved {
            self.builder.position_at_end(s);
        }
        self.propagate_bb.set(Some(bb));
        Ok(bb)
    }

    pub(crate) fn emit_raise(
        &self,
        f: FunctionValue<'ctx>,
        class: IntValue<'ctx>,
        reason: IntValue<'ctx>,
    ) -> CgResult<()> {
        let site = format!("{}:{}", self.module_name, f.get_name().to_string_lossy());
        let ptr = self.static_bytes(site.as_bytes())?;
        self.builder
            .build_call(
                self.rt_fn("mana_rt_note_raise", || {
                    self.ctx.void_type().fn_type(
                        &[
                            BasicMetadataTypeEnum::PointerType(self.ptrt),
                            BasicMetadataTypeEnum::IntType(self.i64t),
                            BasicMetadataTypeEnum::IntType(self.i64t),
                        ],
                        false,
                    )
                }),
                &[
                    ptr.into(),
                    self.i64t.const_int(site.len() as u64, false).into(),
                    reason.into(),
                ],
                "",
            )
            .map_err(be)?;
        let ctx = self.ctx_val();
        self.mem_store(ctx, CTX_EXC_CLASS, class, MemKind::Ctx)?;
        self.mem_store(ctx, CTX_EXC_REASON, reason, MemKind::Ctx)?;
        let target = self.unwind_target(f)?;
        self.builder
            .build_unconditional_branch(target)
            .map_err(be)?;
        let dead = self.ctx.append_basic_block(f, "dead");
        self.builder.position_at_end(dead);
        Ok(())
    }

    pub(crate) fn check_exc(
        &self,
        f: FunctionValue<'ctx>,
        ret: IntValue<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        let is_exc = self
            .builder
            .build_int_compare(IntPredicate::EQ, ret, self.sentinel(), "is.exc")
            .map_err(be)?;
        let target = self.unwind_target(f)?;
        let cont = self.ctx.append_basic_block(f, "call.ok");
        self.builder
            .build_conditional_branch(is_exc, target, cont)
            .map_err(be)?;
        self.builder.position_at_end(cont);
        Ok(ret)
    }

    /// The third variable holds what `raise` needs, the class. If `handler` uses
    /// the stacktrace, it holds the list of the class and the stacktrace.
    pub(crate) fn bind_try_evars(
        &self,
        scope: &mut Scope<'ctx>,
        evars: &[String],
        class: IntValue<'ctx>,
        reason: IntValue<'ctx>,
        handler: &Expr,
    ) -> CgResult<()> {
        match evars.len() {
            1 => self.bind_var(scope, &evars[0], reason),
            2 => {
                self.bind_var(scope, &evars[0], class)?;
                self.bind_var(scope, &evars[1], reason)
            }
            3 => {
                let mut caught = class;
                if builds_stacktrace(handler) {
                    let callee = self.rt_fn("mana_rt_catch", || self.c_fn_type(0));
                    let call = self
                        .builder
                        .build_call(callee, &[self.ctx_val().into()], "caught")
                        .map_err(be)?;
                    caught = call_result(call)?.into_int_value();
                }
                self.bind_var(scope, &evars[0], class)?;
                self.bind_var(scope, &evars[1], reason)?;
                self.bind_var(scope, &evars[2], caught)
            }
            n => Err(format!("try with {} catch variables is not supported", n)),
        }
    }

    pub(crate) fn guard_badarg(&self, f: FunctionValue<'ctx>, ok: IntValue<'ctx>) -> CgResult<()> {
        let bad = self.ctx.append_basic_block(f, "badarg");
        let cont = self.ctx.append_basic_block(f, "ok");
        self.builder
            .build_conditional_branch(ok, cont, bad)
            .map_err(be)?;
        self.builder.position_at_end(bad);
        let site = format!("{}:{}", self.module_name, f.get_name().to_string_lossy());
        let ptr = self.static_bytes(site.as_bytes())?;
        self.builder
            .build_call(
                self.rt_fn("mana_rt_note_badarg", || {
                    self.ctx.void_type().fn_type(
                        &[
                            BasicMetadataTypeEnum::PointerType(self.ptrt),
                            BasicMetadataTypeEnum::IntType(self.i64t),
                        ],
                        false,
                    )
                }),
                &[
                    ptr.into(),
                    self.i64t.const_int(site.len() as u64, false).into(),
                ],
                "",
            )
            .map_err(be)?;
        let class = self.atom_term("error")?;
        let reason = self.atom_term("badarg")?;
        let ctx = self.ctx_val();
        self.mem_store(ctx, CTX_EXC_CLASS, class, MemKind::Ctx)?;
        self.mem_store(ctx, CTX_EXC_REASON, reason, MemKind::Ctx)?;
        let target = self.unwind_target(f)?;
        self.builder
            .build_unconditional_branch(target)
            .map_err(be)?;
        self.builder.position_at_end(cont);
        Ok(())
    }

    /// The first argument of `raise` is the third variable of the handler, and that
    /// of `raw_raise` is the class. The class is an atom, so a collection in the
    /// reason does not move it.
    fn raise_args(
        &self,
        f: FunctionValue<'ctx>,
        args: &[Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<(IntValue<'ctx>, IntValue<'ctx>)> {
        let caught = self.compile_value(f, &args[0], scope)?;
        let class = self.call_runtime(f, "mana_rt_caught_class", &[caught])?;
        let reason = self.compile_value(f, &args[1], scope)?;
        Ok((class, reason))
    }

    /// erlc turns `erlang:raise/3` in a catch clause into 'raw_raise'. As in
    /// the BIF, a class that is not valid makes the result the atom badarg.
    pub(crate) fn compile_raw_raise(
        &self,
        f: FunctionValue<'ctx>,
        args: &[Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        let was = self.reason_alloc.replace(true);
        let values = self.raise_args(f, args, scope);
        self.reason_alloc.set(was);
        let (class, reason) = values?;
        self.call_runtime(f, "mana_rt_raise", &[class, reason, self.nil()])
    }

    pub(crate) fn compile_raise(
        &self,
        f: FunctionValue<'ctx>,
        name: &str,
        args: &[Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<()> {
        let was = self.reason_alloc.replace(true);
        let result: CgResult<(IntValue<'ctx>, IntValue<'ctx>)> = (|| {
            let (class, reason) = match name {
                "raise" | "raw_raise" if args.len() >= 2 => self.raise_args(f, args, scope)?,
                "exit" => {
                    let reason = match args.first() {
                        Some(a) => self.compile_value(f, a, scope)?,
                        None => self.nil(),
                    };
                    (self.atom_term("exit")?, reason)
                }
                "throw" => {
                    let reason = match args.first() {
                        Some(a) => self.compile_value(f, a, scope)?,
                        None => self.nil(),
                    };
                    (self.atom_term("throw")?, reason)
                }
                // BEAM reports function_clause as a bare atom.
                _ => {
                    let reason = match args.first() {
                        Some(Expr::Tuple(items))
                            if name == "match_fail"
                                && matches!(
                                    items.first(),
                                    Some(Expr::Lit(Literal::Atom(a))) if a == "function_clause"
                                ) =>
                        {
                            self.atom_term("function_clause")?
                        }
                        Some(a) => self.compile_value(f, a, scope)?,
                        None => self.nil(),
                    };
                    (self.atom_term("error")?, reason)
                }
            };
            Ok((class, reason))
        })();
        let caller = self.cur_fun.borrow().clone();
        let mut letrec = self.letrec_funs.borrow().clone();
        // The reason is in no root, so the other arguments must not collect.
        let mut collects =
            |arg: &Expr| raise_arg_may_gc(arg, &self.module_name, self.gc_set, &mut letrec);
        let args = match (name, args, caller) {
            ("error", [_, args, options @ ..], Some(caller)) if !collects(args) => {
                let options = options.first().filter(|options| !collects(options));
                let args = self.compile_value(f, args, scope);
                let options = options.map(|options| self.compile_value(f, options, scope));
                Some((args, options, caller))
            }
            _ => None,
        };
        self.reason_alloc.set(was);
        let (class, reason) = result?;
        if let Some((args, options, caller)) = args {
            let callee = self.rt_fn("mana_rt_note_error_args", || {
                let mut params = vec![BasicMetadataTypeEnum::PointerType(self.ptrt)];
                params.resize(7, BasicMetadataTypeEnum::IntType(self.i64t));
                self.ctx.void_type().fn_type(&params, false)
            });
            let module = self.atom_term(&self.module_name)?;
            let function = self.atom_term(&caller.name)?;
            let arity = self
                .i64t
                .const_int(((caller.arity as u64) << 3) | TAG_SMALL, false);
            let options = options.unwrap_or_else(|| Ok(self.nil()))?;
            let mut argv: Vec<BasicMetadataValueEnum> = vec![self.ctx_val().into()];
            argv.extend(
                [reason, module, function, args?, arity, options].map(BasicMetadataValueEnum::from),
            );
            self.builder.build_call(callee, &argv, "").map_err(be)?;
        }
        self.emit_raise(f, class, reason)
    }
}

/// The variable of the stacktrace can have another name at its use.
fn builds_stacktrace(e: &Expr) -> bool {
    if matches!(e, Expr::PrimOp { name, .. } if name == "build_stacktrace") {
        return true;
    }
    let mut found = false;
    e.for_each_child(&mut |child| found = found || builds_stacktrace(child));
    found
}
