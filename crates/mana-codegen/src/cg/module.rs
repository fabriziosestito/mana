use crate::*;

/// BEAM replaces the body of such a function. A NIF library that is not loaded
/// raises another reason, which a program can expect.
fn is_nif_stub(body: &Expr) -> bool {
    matches!(body, Expr::Call { module, name, args }
        if module == "erlang" && name == "nif_error"
            && matches!(args.first(), Some(Expr::Lit(Literal::Atom(a))) if a.starts_with("undef")))
}

/// The compiler of Erlang leaves the other attributes out of a beam file.
fn is_kept_attribute(name: &str) -> bool {
    !matches!(
        name,
        "type"
            | "spec"
            | "callback"
            | "opaque"
            | "export_type"
            | "record"
            | "optional_callbacks"
            | "file"
            | "compile"
    )
}

impl<'ctx, 'p> Cg<'ctx, 'p> {
    fn compile_attributes(&self, ast: &Module) -> CgResult<()> {
        let mut list = Expr::Lit(Literal::Nil);
        for (name, value) in ast.attributes.iter().rev() {
            if !is_kept_attribute(name) {
                continue;
            }
            let name = Expr::Lit(Literal::Atom(name.clone()));
            let pair = Expr::Tuple(vec![name, value.clone()]);
            if !is_static_term(&pair) {
                self.warn(format!(
                    "{}: module_info lacks an attribute with a map or a large integer",
                    self.module_name
                ));
                continue;
            }
            list = Expr::Cons(Box::new(pair), Box::new(list));
        }
        let some_fun = self.fns.borrow().values().next().copied();
        if let (Expr::Cons(..), Some(f)) = (&list, some_fun) {
            self.attributes.set(self.const_term(f, &list)?);
        }
        Ok(())
    }

    pub(crate) fn compile(
        &self,
        ast: &Module,
        include: &HashSet<FunName>,
        entry: Option<&FunName>,
    ) -> CgResult<()> {
        self.atom_global(&ast.name);
        self.fun_origins
            .replace(FunOrigins::from_annotation(&ast.annotation)?);
        for (fname, _) in &ast.definitions {
            if include.contains(fname) {
                self.atom_global(&fname.name);
            }
        }
        let exported: HashSet<&FunName> = ast.exports.iter().collect();
        for (fname, fun) in &ast.definitions {
            if !include.contains(fname) {
                continue;
            }
            let f = self.declare_compiled(&mangle(&self.module_name, fname), fun.params.len());
            self.fns.borrow_mut().insert(fname.clone(), f);
            if exported.contains(fname)
                && fname.name != "module_info"
                && !is_bif(&self.module_name, &fname.name, fname.arity)
            {
                self.exports.borrow_mut().push((fname.clone(), f));
            }
        }
        self.compile_attributes(ast)?;

        for (fname, fun) in &ast.definitions {
            if !include.contains(fname) {
                continue;
            }
            if self.emit_native_override(fname)? {
                continue;
            }
            let native;
            let mut fun = fun;
            if is_nif_stub(&fun.body) {
                if !is_bif(&self.module_name, &fname.name, fname.arity) {
                    self.emit_missing_nif(fname)?;
                    continue;
                }
                // A call inside the module reaches this body.
                native = Fun {
                    name: None,
                    params: fun.params.clone(),
                    body: Expr::Call {
                        module: self.module_name.clone(),
                        name: fname.name.clone(),
                        args: fun.params.iter().cloned().map(Expr::Var).collect(),
                    },
                };
                fun = &native;
            }
            if let Err(e) = self.compile_fn(fname, fun) {
                self.warn(format!(
                    "{}:{}/{} stubbed (unsupported: {})",
                    self.module_name, fname.name, fname.arity, e
                ));
                let msg = format!("{}:{}/{}: {}", self.module_name, fname.name, fname.arity, e);
                let fv = self.fns.borrow()[fname];
                self.emit_unsupported_stub(fv, &msg)?;
                loop {
                    let next = self.pending.borrow_mut().pop();
                    let Some(l) = next else { break };
                    let lf = self.lifted.borrow()[l.f_index];
                    self.emit_unsupported_stub(lf, &msg)?;
                }
            }
            self.drain_lifts()?;
        }

        match entry {
            Some(e) => self.emit_main(e),
            None => Ok(()),
        }
    }

    /// Makes native functions callable through the export table.
    pub(crate) fn export_natives(&self, natives: &BTreeSet<(String, FunName)>) -> CgResult<()> {
        for (module, fname) in natives {
            self.atom_global(module);
            self.atom_global(&fname.name);
            let shim = self.fun_shim(Some(module), fname)?;
            let c_code = self.ccc_shim_wrapper(shim, fname.arity)?;
            self.native_exports
                .borrow_mut()
                .push((module.clone(), fname.clone(), c_code, shim));
        }
        Ok(())
    }

    pub(crate) fn emit_unsupported_stub(&self, f: FunctionValue<'ctx>, msg: &str) -> CgResult<()> {
        // If you erase a block that another block still branches to, the
        // module becomes corrupt. LLVM erase does not fix up uses.
        for bb in f.get_basic_blocks() {
            if bb.get_terminator().is_none() {
                self.builder.position_at_end(bb);
                self.builder.build_unreachable().map_err(be)?;
            }
        }
        let entry = match f.get_first_basic_block() {
            Some(first) => self.ctx.prepend_basic_block(first, "stub.entry"),
            None => self.ctx.append_basic_block(f, "entry"),
        };
        self.builder.position_at_end(entry);
        if self.can_raise(f) {
            let ctx = f.get_nth_param(0).unwrap().into_pointer_value();
            let result = self.message_call("mana_rt_raise_unsupported", ctx, msg)?;
            self.builder.build_return(Some(&result)).map_err(be)?;
            return Ok(());
        }
        self.emit_exit(msg)
    }

    /// The body of a fun of a function that is not in the program.
    pub(crate) fn emit_missing_fun(&self, f: FunctionValue<'ctx>, call: &str) -> CgResult<()> {
        let entry = self.ctx.append_basic_block(f, "entry");
        self.builder.position_at_end(entry);
        let ctx = f.get_nth_param(0).unwrap().into_pointer_value();
        let msg = format!("{}: call of missing function {call}", self.module_name);
        let result = self.message_call("mana_rt_raise_missing", ctx, &msg)?;
        self.builder.build_return(Some(&result)).map_err(be)?;
        Ok(())
    }

    /// The callers of `f` check for an exception. They do not after a call of a
    /// function that the analysis has found not to raise.
    fn can_raise(&self, f: FunctionValue<'ctx>) -> bool {
        let name = self
            .fns
            .borrow()
            .iter()
            .find_map(|(name, v)| (*v == f).then(|| name.clone()));
        name.is_none_or(|name| self.raise_set.contains(&(self.module_name.clone(), name)))
    }

    fn message_call(
        &self,
        symbol: &str,
        ctx: PointerValue<'ctx>,
        msg: &str,
    ) -> CgResult<IntValue<'ctx>> {
        let ptr = self.static_bytes(msg.as_bytes())?;
        let len = self.i64t.const_int(msg.len() as u64, false);
        let callee = self.rt_fn(symbol, || {
            let ptr = BasicMetadataTypeEnum::PointerType(self.ptrt);
            let int = BasicMetadataTypeEnum::IntType(self.i64t);
            self.i64t.fn_type(&[ptr, ptr, int], false)
        });
        let call = self
            .builder
            .build_call(callee, &[ctx.into(), ptr.into(), len.into()], "raise")
            .map_err(be)?;
        Ok(call_result(call)?.into_int_value())
    }

    /// Ends the program with a message.
    fn emit_exit(&self, msg: &str) -> CgResult<()> {
        let ptr = self.static_bytes(msg.as_bytes())?;
        let len = self.i64t.const_int(msg.len() as u64, false);
        let callee = self.rt_fn("mana_rt_unsupported", || {
            let ptr = BasicMetadataTypeEnum::PointerType(self.ptrt);
            let int = BasicMetadataTypeEnum::IntType(self.i64t);
            self.ctx.void_type().fn_type(&[ptr, int], false)
        });
        self.builder
            .build_call(callee, &[ptr.into(), len.into()], "")
            .map_err(be)?;
        self.builder.build_unreachable().map_err(be)?;
        Ok(())
    }

    /// The module, or only this function of it, is not in the program.
    pub(crate) fn is_missing(&self, module: &str, name: &str, arity: usize) -> bool {
        let missing = self.missing.borrow();
        missing.contains(module) || missing.contains(&format!("{module}:{name}/{arity}"))
    }

    pub(crate) fn emit_missing_call_abort(
        &self,
        f: FunctionValue<'ctx>,
        module: &str,
        name: &str,
        arity: usize,
    ) -> CgResult<IntValue<'ctx>> {
        let call = format!("{module}:{name}/{arity}");
        let what = format!("call of missing function {call}");
        self.emit_abort(f, "mana_rt_raise_missing", &what)
    }

    /// A call of a function that is not in the program.
    pub(crate) fn compile_missing_call(
        &self,
        f: FunctionValue<'ctx>,
        module: &str,
        name: &str,
        args: &[Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        match silent_log(name, args.len()) {
            Some(result) if module == LOGGER => {
                self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
                match result {
                    "[]" => Ok(self.nil()),
                    atom => self.atom_term(atom),
                }
            }
            _ => {
                self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
                self.emit_missing_call_abort(f, module, name, args.len())
            }
        }
    }

    /// Raises when the code is reached, and lets the rest of the function
    /// compile.
    pub(crate) fn emit_call_abort(
        &self,
        f: FunctionValue<'ctx>,
        what: &str,
    ) -> CgResult<IntValue<'ctx>> {
        self.emit_abort(f, "mana_rt_raise_unsupported", what)
    }

    fn emit_abort(
        &self,
        f: FunctionValue<'ctx>,
        symbol: &str,
        what: &str,
    ) -> CgResult<IntValue<'ctx>> {
        let msg = format!("{}: {what}", self.module_name);
        let caught = !self.handlers.borrow().is_empty();
        if caught || self.can_raise(f) {
            let result = self.message_call(symbol, self.ctx_val(), &msg)?;
            return self.check_exc(f, result);
        }
        self.emit_exit(&msg)?;
        let dead = self.ctx.append_basic_block(f, "missing.dead");
        self.builder.position_at_end(dead);
        Ok(self.nil())
    }

    pub(crate) fn emit_native_override(&self, fname: &FunName) -> CgResult<bool> {
        const SMALL0: u64 = TAG_SMALL;
        const SMALL1: u64 = (1 << 3) | TAG_SMALL;
        let plan: (&str, usize, &[u64]) =
            match (self.module_name.as_str(), fname.name.as_str(), fname.arity) {
                ("lists", "reverse", 2) => ("mana_rt_lists_reverse", 0, &[]),
                ("lists", "member", 2) => ("mana_rt_lists_member", 0, &[]),
                ("lists", "keyfind", 3) => ("mana_rt_lists_keyfind", 0, &[KEYFIND_TUPLE]),
                ("lists", "keymember", 3) => ("mana_rt_lists_keyfind", 0, &[KEYFIND_MEMBER]),
                ("lists", "keysearch", 3) => ("mana_rt_lists_keyfind", 0, &[KEYFIND_SEARCH]),
                ("binary", "split", 2) => ("mana_rt_binary_split", 0, &[NIL]),
                ("binary", "split", 3) => ("mana_rt_binary_split", 0, &[]),
                ("binary", "match", 2) => ("mana_rt_binary_match", 0, &[NIL, BIN_MATCH_FIRST]),
                ("binary", "match", 3) => ("mana_rt_binary_match", 0, &[BIN_MATCH_FIRST]),
                // TODO(bitstring): it appends 4 bits at a time.
                ("binary", "decode_hex2", 2) => ("mana_rt_decode_hex_rest", 0, &[]),
                ("binary", "matches", 2) => ("mana_rt_binary_match", 0, &[NIL, BIN_MATCH_ALL]),
                ("binary", "matches", 3) => ("mana_rt_binary_match", 0, &[BIN_MATCH_ALL]),
                ("binary", "copy", 1) => ("mana_rt_binary_copy", 0, &[SMALL1]),
                ("binary", "copy", 2) => ("mana_rt_binary_copy", 0, &[]),
                ("binary", "at", 2) => ("mana_rt_binary_at", 0, &[0]),
                ("binary", "first", 1) => ("mana_rt_binary_at", 0, &[SMALL0, 0]),
                ("binary", "last", 1) => ("mana_rt_binary_at", 0, &[SMALL0, 1]),
                ("binary", "encode_unsigned", 1) => ("mana_rt_binary_encode_unsigned", 0, &[0]),
                ("binary", "encode_unsigned", 2) => ("mana_rt_binary_encode_unsigned", 0, &[]),
                ("binary", "decode_unsigned", 1) => ("mana_rt_binary_decode_unsigned", 0, &[0]),
                ("binary", "decode_unsigned", 2) => ("mana_rt_binary_decode_unsigned", 0, &[]),
                ("binary", "longest_common_prefix", 1) => ("mana_rt_binary_lcp", 0, &[0]),
                ("binary", "longest_common_suffix", 1) => ("mana_rt_binary_lcp", 0, &[1]),
                ("binary", "list_to_bin", 1) => ("mana_rt_list_to_binary", 0, &[]),
                ("binary", "referenced_byte_size", 1) => ("mana_rt_byte_size", 0, &[]),
                ("os", "system_time", 0) => (
                    "mana_rt_system_time",
                    0,
                    &[(1_000_000_000u64 << 3) | TAG_SMALL],
                ),
                ("os", "system_time", 1) => ("mana_rt_system_time", 0, &[]),
                ("os", "perf_counter", 0) => (
                    "mana_rt_monotonic_time",
                    0,
                    &[(1_000_000_000u64 << 3) | TAG_SMALL],
                ),
                ("os", "unsetenv", 1) => ("mana_rt_os_putenv", 0, &[0]),
                // TODO(bitstring): these functions decompose the bits of a
                // float with sub-byte segments.
                ("Elixir.Float", "ratio", 1) => ("mana_rt_float_ratio", 0, &[]),
                ("Elixir.Float", "round", 2) => ("mana_rt_float_prec", 0, &[FLOAT_PREC_ROUND]),
                ("Elixir.Float", "ceil", 2) => ("mana_rt_float_prec", 0, &[FLOAT_PREC_CEIL]),
                ("Elixir.Float", "floor", 2) => ("mana_rt_float_prec", 0, &[FLOAT_PREC_FLOOR]),
                // TODO(bitstring): it matches the sign bit with a 1-bit segment.
                ("io_lib_format", "signbit", 1) => ("mana_rt_float_signbit", 0, &[]),
                ("file_io_server", "cafu", 6) => ("mana_rt_file_io_cafu", 0, &[]),
                ("file", "native_name_encoding", 0) => ("mana_rt_file_name_encoding", 0, &[]),
                // TODO(gzip-files): run raw_file_io_inflate and raw_file_io_deflate.
                ("raw_file_io_compressed", "open_layer", 3) => {
                    let f = self.fns.borrow()[fname];
                    self.emit_unsupported_stub(f, "file:open with the mode compressed")?;
                    return Ok(true);
                }
                (module, name, arity) => match nif(module, name, arity) {
                    Some(symbol) => (symbol, 0, &[]),
                    None => return Ok(false),
                },
            };
        let f = self.fns.borrow()[fname];
        let entry = self.ctx.append_basic_block(f, "entry");
        self.builder.position_at_end(entry);
        self.cur_ctx
            .set(Some(f.get_nth_param(0).unwrap().into_pointer_value()));
        self.handlers.borrow_mut().clear();
        self.propagate_bb.set(None);
        self.cur_frame.set(None);
        if plan.0.is_empty() {
            let v = self.param_at(f, 0, fname.arity)?;
            self.builder.build_return(Some(&v)).map_err(be)?;
            return Ok(true);
        }
        let mut cargs: Vec<BasicMetadataValueEnum> = vec![self.ctx_val().into()];
        for i in 0..fname.arity - plan.1 {
            cargs.push(self.param_at(f, i, fname.arity)?.into());
        }
        for &c in plan.2 {
            cargs.push(self.i64t.const_int(c, false).into());
        }
        let nparams = cargs.len() - 1;
        let callee = self.rt_fn(plan.0, || {
            let mut ps: Vec<BasicMetadataTypeEnum> =
                vec![BasicMetadataTypeEnum::PointerType(self.ptrt)];
            ps.extend((0..nparams).map(|_| BasicMetadataTypeEnum::IntType(self.i64t)));
            self.i64t.fn_type(&ps, false)
        });
        let call = self
            .builder
            .build_call(callee, &cargs, "natbif")
            .map_err(be)?;
        let v = call_result(call)?;
        self.builder.build_return(Some(&v)).map_err(be)?;
        Ok(true)
    }

    /// The body of a NIF that has no native function here.
    fn emit_missing_nif(&self, fname: &FunName) -> CgResult<()> {
        let name = format!("{}:{}/{}", self.module_name, fname.name, fname.arity);
        let f = self.fns.borrow()[fname];
        self.emit_unsupported_stub(f, &format!("unsupported NIF {name}"))
    }

    pub(crate) fn compile_fn(&self, fname: &FunName, fun: &Fun) -> CgResult<()> {
        self.cur_fun.replace(Some(fname.clone()));
        let f = self.fns.borrow()[fname];
        let entry = self.ctx.append_basic_block(f, "entry");
        self.builder.position_at_end(entry);
        self.cur_ctx
            .set(Some(f.get_nth_param(0).unwrap().into_pointer_value()));
        self.handlers.borrow_mut().clear();
        self.propagate_bb.set(None);
        let n = fun.params.len();
        let mut vals: Vec<IntValue> = (0..n)
            .map(|i| self.param_at(f, i, n))
            .collect::<CgResult<_>>()?;
        // A loop that only yields keeps its parameters in registers, and roots
        // them when it does yield.
        let may_gc = self
            .gc_set
            .contains(&(self.module_name.clone(), fname.clone()));
        let bare = without_tail_calls(&fun.body);
        if may_gc && !self.expr_gc(&bare) {
            self.setup_frame(&bare, &fun.params, &[])?;
            vals = self.emit_frameless_yield(f, vals)?;
        } else {
            self.setup_frame(&fun.body, &fun.params, &[])?;
        }
        let mut scope = Scope::default();
        for (i, p) in fun.params.iter().enumerate() {
            let v = vals[i];
            v.set_name(p);
            self.bind_var(&mut scope, p, v)?;
        }
        self.emit_reduction_check(f)?;
        self.liveness.replace(Liveness::of(&fun.body, &fun.params));
        let r = self.compile_tail(f, &fun.body, &mut scope);
        self.liveness.take();
        self.patch_frame();
        r
    }

    /// The reduction check of a function without a frame. Returns `vals` as
    /// they are after a possible yield.
    fn emit_frameless_yield(
        &self,
        f: FunctionValue<'ctx>,
        vals: Vec<IntValue<'ctx>>,
    ) -> CgResult<Vec<IntValue<'ctx>>> {
        let frame_ty = self.i64t.array_type(vals.len() as u32 + 2);
        let frame = self
            .builder
            .build_alloca(frame_ty, "yield.frame")
            .map_err(be)?;
        let entry = self.builder.get_insert_block().unwrap();
        let (yield_bb, cont) = self.emit_reduction_branch(f)?;
        let ctx = self.ctx_val();
        let prev = self.mem_load(ctx, CTX_ROOTS, MemKind::Ctx)?;
        self.mem_store(frame, 0, prev, MemKind::Frame)?;
        let len = self.i64t.const_int(vals.len() as u64, false);
        self.mem_store(frame, 1, len, MemKind::Frame)?;
        for (i, v) in vals.iter().enumerate() {
            self.mem_store(frame, 2 + i as u64, *v, MemKind::Frame)?;
        }
        let frame_int = self
            .builder
            .build_ptr_to_int(frame, self.i64t, "yield.addr")
            .map_err(be)?;
        self.mem_store(ctx, CTX_ROOTS, frame_int, MemKind::Ctx)?;
        self.builder
            .build_call(self.rt_p_void("mana_rt_yield"), &[ctx.into()], "")
            .map_err(be)?;
        self.mem_store(ctx, CTX_ROOTS, prev, MemKind::Ctx)?;
        let moved: Vec<IntValue> = (0..vals.len())
            .map(|i| self.mem_load(frame, 2 + i as u64, MemKind::Frame))
            .collect::<CgResult<_>>()?;
        self.builder.build_unconditional_branch(cont).map_err(be)?;
        self.builder.position_at_end(cont);
        vals.iter()
            .zip(&moved)
            .map(|(old, new)| {
                let phi = self.builder.build_phi(self.i64t, "arg").map_err(be)?;
                phi.add_incoming(&[(old, entry), (new, yield_bb)]);
                Ok(phi.as_basic_value().into_int_value())
            })
            .collect()
    }

    pub(crate) fn emit_reduction_check(&self, f: FunctionValue<'ctx>) -> CgResult<()> {
        if !self.framed() {
            return Ok(());
        }
        let (_, cont) = self.emit_reduction_branch(f)?;
        self.builder
            .build_call(
                self.rt_p_void("mana_rt_yield"),
                &[self.ctx_val().into()],
                "",
            )
            .map_err(be)?;
        self.builder.build_unconditional_branch(cont).map_err(be)?;
        self.builder.position_at_end(cont);
        Ok(())
    }

    /// Counts one reduction. Leaves the builder in the block that must yield,
    /// and returns it with the block that continues.
    fn emit_reduction_branch(
        &self,
        f: FunctionValue<'ctx>,
    ) -> CgResult<(BasicBlock<'ctx>, BasicBlock<'ctx>)> {
        let ctx = self.ctx_val();
        let red = self.mem_load(ctx, CTX_REDUCTIONS, MemKind::Ctx)?;
        let dec = self
            .builder
            .build_int_sub(red, self.i64t.const_int(1, false), "red.dec")
            .map_err(be)?;
        self.mem_store(ctx, CTX_REDUCTIONS, dec, MemKind::Ctx)?;
        let out = self
            .builder
            .build_int_compare(IntPredicate::SLT, dec, self.i64t.const_zero(), "red.out")
            .map_err(be)?;
        let yield_bb = self.ctx.append_basic_block(f, "yield");
        let cont = self.ctx.append_basic_block(f, "red.cont");
        self.builder
            .build_conditional_branch(out, yield_bb, cont)
            .map_err(be)?;
        self.builder.position_at_end(yield_bb);
        Ok((yield_bb, cont))
    }

    pub(crate) fn warn(&self, msg: String) {
        self.warnings.borrow_mut().push(msg);
    }

    pub(crate) fn drain_lifts(&self) -> CgResult<()> {
        loop {
            // A `while let` scrutinee holds the RefMut across the body, and
            // bodies push new lifts.
            let next = self.pending.borrow_mut().pop();
            let Some(l) = next else { break };
            let f = self.lifted.borrow()[l.f_index];
            if let Err(e) = self.compile_lift(f, &l) {
                self.warn(format!(
                    "{} lifted fun stubbed (unsupported: {})",
                    self.module_name, e
                ));
                let msg = format!("{}: anonymous fun: {}", self.module_name, e);
                self.emit_unsupported_stub(f, &msg)?;
            }
        }
        Ok(())
    }

    pub(crate) fn compile_lift(&self, f: FunctionValue<'ctx>, l: &Lift) -> CgResult<()> {
        self.cur_fun.replace(None);
        {
            let entry = self.ctx.append_basic_block(f, "entry");
            self.builder.position_at_end(entry);
            self.cur_ctx
                .set(Some(f.get_nth_param(0).unwrap().into_pointer_value()));
            self.handlers.borrow_mut().clear();
            self.propagate_bb.set(None);

            let mut var_names: Vec<String> = l.params.clone();
            var_names.extend(l.captures.iter().chain(&l.own_closure).cloned());
            let letrec_names: Vec<FunName> = l.funs.iter().map(|(n, _)| n.clone()).collect();
            let n = l.params.len() + 1;
            let vals: Vec<IntValue> = (0..n)
                .map(|i| self.param_at(f, i, n))
                .collect::<CgResult<_>>()?;
            self.setup_frame(&l.body, &var_names, &letrec_names)?;

            let mut scope = Scope::default();
            for (i, p) in l.params.iter().enumerate() {
                let v = vals[i];
                v.set_name(p);
                self.bind_var(&mut scope, p, v)?;
            }
            let closure = vals[l.params.len()];
            closure.set_name("closure");
            if !l.captures.is_empty() {
                let p = self
                    .builder
                    .build_int_to_ptr(closure, self.ptrt, "env.ptr")
                    .map_err(be)?;
                for (i, cap) in l.captures.iter().enumerate() {
                    let v = self.load_word(p, 2 + i as u64)?;
                    v.set_name(cap);
                    self.bind_var(&mut scope, cap, v)?;
                }
            }
            if let Some(name) = &l.own_closure {
                self.bind_var(&mut scope, name, closure)?;
            }
            scope.funs.extend(l.funs.iter().cloned());
            self.emit_reduction_check(f)?;
            self.liveness.replace(Liveness::of(&l.body, &var_names));
            let r = self.compile_tail(f, &l.body, &mut scope);
            self.liveness.take();
            self.patch_frame();
            r?;
        }
        Ok(())
    }

    /// Fun bodies are `tailcc` with the uniform prototype. The runtime cannot
    /// call tailcc code directly (callee-pop versus caller-pop).
    pub(crate) fn emit_call_fun_trampoline(&self) -> CgResult<()> {
        let mut params: Vec<BasicMetadataTypeEnum> =
            vec![BasicMetadataTypeEnum::PointerType(self.ptrt)];
        params.extend((0..NREG).map(|_| BasicMetadataTypeEnum::IntType(self.i64t)));
        params.push(BasicMetadataTypeEnum::PointerType(self.ptrt));
        let t = self
            .module
            .add_function("mana_call_fun", self.i64t.fn_type(&params, false), None);
        let bb = self.ctx.append_basic_block(t, "entry");
        self.builder.position_at_end(bb);
        let argv: Vec<BasicMetadataValueEnum> = (0..=NREG)
            .map(|i| t.get_nth_param(i as u32).unwrap().into())
            .collect();
        let code = t
            .get_nth_param(1 + NREG as u32)
            .unwrap()
            .into_pointer_value();
        let call = self
            .builder
            .build_indirect_call(self.term_fn_type(0), code, &argv, "fun")
            .map_err(be)?;
        call.set_call_convention(Self::TAILCC);
        let v = call_result(call)?;
        self.builder.build_return(Some(&v)).map_err(be)?;
        Ok(())
    }

    pub(crate) fn emit_main(&self, entry: &FunName) -> CgResult<()> {
        self.emit_call_fun_trampoline()?;
        let undef = self.declare_compiled("mana_fun_undef", 0);
        {
            let bb = self.ctx.append_basic_block(undef, "entry");
            self.builder.position_at_end(bb);
            let ctx = undef.get_nth_param(0).unwrap().into_pointer_value();
            let class = self.atom_term("error")?;
            let reason = self.atom_term("undef")?;
            self.mem_store(ctx, CTX_EXC_CLASS, class, MemKind::Ctx)?;
            self.mem_store(ctx, CTX_EXC_REASON, reason, MemKind::Ctx)?;
            self.builder
                .build_return(Some(&self.sentinel()))
                .map_err(be)?;
        }
        let i32t = self.ctx.i32_type();
        let main = self
            .module
            .add_function("main", i32t.fn_type(&[], false), None);
        let bb = self.ctx.append_basic_block(main, "entry");
        self.builder.position_at_end(bb);
        let init = self
            .builder
            .build_call(self.rt_init(), &[], "ctx")
            .map_err(be)?;
        let ctx = call_result(init)?.into_pointer_value();
        let names = [
            "normal",
            "killed",
            "kill",
            "EXIT",
            "DOWN",
            "process",
            "noproc",
            "true",
            "false",
            "badarg",
            "error",
            "badmap",
            "badkey",
            "undef",
            "ok",
            "module",
            "nofile",
            "value",
            "undefined",
            "badarith",
        ];
        let mut atom_args: Vec<BasicMetadataValueEnum> = Vec::new();
        for n in names {
            atom_args.push(self.atom_term(n)?.into());
        }
        self.builder
            .build_call(self.rt_register_atoms(), &atom_args, "")
            .map_err(be)?;

        self.builder
            .build_call(
                self.rt_p_void("mana_rt_seed_elixir_config"),
                &[ctx.into()],
                "",
            )
            .map_err(be)?;

        for server in self.servers.borrow().iter() {
            let name = self.atom_term(server.name)?;
            let module = self.atom_term(server.module)?;
            let arg = match server.arg {
                Some(arg) => self.atom_term(arg)?,
                None => self.nil(),
            };
            let symbol = match server.behaviour {
                Behaviour::GenServer => "mana_rt_add_server",
                Behaviour::GenEvent => "mana_rt_add_event_manager",
                Behaviour::Own => "mana_rt_add_own_server",
            };
            let callee = self.rt_fn(symbol, || self.c_fn_type(3));
            let args = [ctx.into(), name.into(), module.into(), arg.into()];
            self.builder.build_call(callee, &args, "").map_err(be)?;
        }

        let target = self.fns.borrow()[entry];
        let target = self.ccc_wrapper(target, 0);
        let entry_ptr = target.as_global_value().as_pointer_value();
        let call = self
            .builder
            .build_call(self.rt_run(), &[ctx.into(), entry_ptr.into()], "ret")
            .map_err(be)?;
        let ret = call_result(call)?.into_int_value();
        let is_exc = self
            .builder
            .build_int_compare(IntPredicate::EQ, ret, self.sentinel(), "is.exc")
            .map_err(be)?;
        let bad = self.ctx.append_basic_block(main, "uncaught");
        let ok = self.ctx.append_basic_block(main, "ok");
        self.builder
            .build_conditional_branch(is_exc, bad, ok)
            .map_err(be)?;
        self.builder.position_at_end(bad);
        self.builder
            .build_call(self.rt_uncaught(), &[ctx.into()], "")
            .map_err(be)?;
        self.builder.build_unreachable().map_err(be)?;
        self.builder.position_at_end(ok);
        self.builder
            .build_return(Some(&i32t.const_zero()))
            .map_err(be)?;
        Ok(())
    }
}
