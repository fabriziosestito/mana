use crate::*;

impl<'ctx, 'p> Cg<'ctx, 'p> {
    pub(crate) fn compile_bif(
        &self,
        f: FunctionValue<'ctx>,
        module: &str,
        name: &str,
        args: &[Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        if module == "maps" {
            return self.compile_maps_bif(f, name, args, scope);
        }
        if module == "gen_tcp" || module == "inet" {
            return self.compile_tcp_bif(f, module, name, args, scope);
        }
        if module == "crypto" {
            return self.compile_crypto_bif(f, name, args, scope);
        }
        if takes_device(module, name, args.len()) && !is_standard_device(&args[0]) {
            return self.compile_io_device_bif(f, name, args, scope);
        }
        if is_io_format(module, name, args.len()) {
            // The device decides nothing but the target of put_chars, so it can
            // be evaluated with the text.
            let (device, format, fargs) = match args {
                [format] => (None, format, Expr::Lit(Literal::Nil)),
                [format, fargs] => (None, format, fargs.clone()),
                [device, format, fargs] => (Some(device), format, fargs.clone()),
                _ => unreachable!("is_io_format checks the arity"),
            };
            let text = Expr::Call {
                module: "io_lib".into(),
                name: io_lib_format().name,
                args: vec![format.clone(), fargs],
            };
            let put_args: Vec<Expr> = device.cloned().into_iter().chain([text]).collect();
            return self.compile_io_bif(f, "put_chars", &put_args, scope);
        }
        if module == "init" {
            // A native binary has no emulator flags.
            return match (name, args.len()) {
                ("get_arguments", 0) => Ok(self.nil()),
                ("get_argument", 1) => self.atom_term("error"),
                _ => self.emit_missing_call_abort(f, module, name, args.len()),
            };
        }
        if module == "io" {
            return self.compile_io_bif(f, name, args, scope);
        }
        if module == "unicode" {
            return self.compile_unicode_bif(f, name, args, scope);
        }
        if module == "persistent_term" {
            return self.compile_pt_bif(f, name, args, scope);
        }
        if module == "code" {
            return self.compile_code_bif(f, name, args, scope);
        }
        if module == "math" {
            return self.compile_math_bif(f, name, args, scope);
        }
        if module == "re" {
            return self.compile_re_bif(f, name, args, scope);
        }
        if module == "timer" {
            return self.compile_timer_bif(f, name, args, scope);
        }
        if module == "ets" {
            return self.compile_ets_bif(f, name, args, scope);
        }
        if module == "application" {
            return self.compile_application_bif(f, name, args, scope);
        }
        if module == "erts_internal" {
            if let Some(v) = self.compile_erts_internal_bif(f, name, args, scope)? {
                return Ok(v);
            }
        }
        if module == "net_kernel" && (name, args.len()) == ("dflag_unicode_io", 1) {
            self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
            return self.atom_term("true");
        }
        if module == "net_kernel" && name == "monitor_nodes" {
            self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
            return self.atom_term("ok");
        }
        if module == "zlib" {
            if let Some(v) = self.compile_zlib_bif(f, name, args, scope)? {
                return Ok(v);
            }
        }
        if matches!(
            module,
            "erts_internal"
                | "elixir_erl"
                | "erl_eval"
                | "beam_lib"
                | "global"
                | "global_group"
                | "net_kernel"
                | "zlib"
        ) {
            self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
            let module_atom = self.atom_term(module)?;
            let reason = self.eternal_pair("unsupported", module_atom)?;
            let class = self.atom_term("error")?;
            let ctx = self.ctx_val();
            self.mem_store(ctx, CTX_EXC_CLASS, class, MemKind::Ctx)?;
            self.mem_store(ctx, CTX_EXC_REASON, reason, MemKind::Ctx)?;
            let target = self.unwind_target(f)?;
            self.builder
                .build_unconditional_branch(target)
                .map_err(be)?;
            let dead = self.ctx.append_basic_block(f, "unsup.dead");
            self.builder.position_at_end(dead);
            return Ok(self.i64t.get_undef());
        }
        if module == "file" || module == "prim_file" {
            return self.compile_file_bif(f, module, name, args, scope);
        }
        if module == "logger" {
            // TODO(logger): write a real stderr handler.
            self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
            return match name {
                "allow" => self.atom_term("false"),
                // Logger.metadata matches on undefined | map.
                "get_process_metadata" => self.atom_term("undefined"),
                _ => self.atom_term("ok"),
            };
        }
        if matches!(
            (name, args.len()),
            ("error", 1) | ("error", 2) | ("exit", 1) | ("throw", 1)
        ) {
            self.compile_raise(f, name, args, scope)?;
            return Ok(self.i64t.get_undef());
        }
        if name == "error" && args.len() == 3 {
            // TODO(stacktraces): error/3 drops the error_info options.
            self.compile_raise(f, "error", &args[..1], scope)?;
            return Ok(self.i64t.get_undef());
        }
        if name == "nif_error" {
            self.compile_raise(f, "error", &args[..1], scope)?;
            return Ok(self.i64t.get_undef());
        }

        let argv = self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;

        if let Some(v) = self.bif_arith(f, name, &argv)? {
            return Ok(v);
        }
        if let Some(v) = self.bif_process(f, name, &argv)? {
            return Ok(v);
        }
        if let Some(v) = self.bif_type_tests(f, name, &argv)? {
            return Ok(v);
        }
        if let Some(v) = self.bif_pdict_timers(f, name, &argv)? {
            return Ok(v);
        }
        if let Some(v) = self.bif_system(f, name, &argv)? {
            return Ok(v);
        }
        if let Some(v) = self.bif_binaries(f, name, &argv)? {
            return Ok(v);
        }
        if let Some(v) = self.bif_lists_tuples_maps(f, name, &argv)? {
            return Ok(v);
        }
        if name == "group_leader" && argv.is_empty() {
            // TODO(io): there is no group leader. The rest of io:request/3
            // must compile.
            return self.emit_call_abort(f, "unsupported BIF erlang:group_leader/0");
        }
        Err(format!("unsupported BIF erlang:{}/{}", name, argv.len()))
    }
}
