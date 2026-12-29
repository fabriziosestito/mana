use crate::*;

impl<'ctx, 'p> Cg<'ctx, 'p> {
    /// Calls a runtime function that takes the context and terms and returns a
    /// term or the exception sentinel.
    pub(crate) fn call_runtime(
        &self,
        f: FunctionValue<'ctx>,
        symbol: &str,
        argv: &[IntValue<'ctx>],
    ) -> CgResult<IntValue<'ctx>> {
        let callee = self.rt_fn(symbol, || self.c_fn_type(argv.len()));
        let mut cargs: Vec<BasicMetadataValueEnum> = vec![self.ctx_val().into()];
        cargs.extend(argv.iter().map(|&a| BasicMetadataValueEnum::from(a)));
        let call = self.builder.build_call(callee, &cargs, "rt").map_err(be)?;
        let v = call_result(call)?.into_int_value();
        self.check_exc(f, v)
    }

    pub(crate) fn compile_bif(
        &self,
        f: FunctionValue<'ctx>,
        module: &str,
        name: &str,
        args: &[Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        // logger is the exception: a direct call of any function does nothing.
        if module != "logger" && !native_arities(module, name).contains(&args.len()) {
            return self.compile_unsupported_bif(f, module, name, args, scope);
        }
        if let Some(symbol) = module_bif(module, name, args.len()) {
            let mut argv = self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
            // The length of the MAC, for the function without one.
            if matches!((module, name), ("crypto", "mac" | "mac_final")) {
                argv.push(self.i64t.const_zero());
            }
            return self.call_runtime(f, symbol, &argv);
        }
        if module == "maps" {
            return self.compile_maps_bif(f, name, args, scope);
        }
        if module == "gen_tcp" || module == "inet" {
            return self.compile_tcp_bif(f, module, name, args, scope);
        }
        if takes_device(module, name, args.len()) && !is_standard_device(&args[0]) {
            return self.compile_io_device_bif(f, module, name, args, scope);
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
                ("get_plain_arguments", 0) => self.call_runtime(f, "mana_rt_plain_arguments", &[]),
                ("stop", 0) => {
                    let status = self.i64t.const_int(TAG_SMALL, false);
                    self.call_runtime(f, "mana_rt_init_stop", &[status])
                }
                ("stop", 1) => {
                    let argv = self.eval_siblings(f, &[&args[0]], scope)?;
                    self.call_runtime(f, "mana_rt_init_stop", &argv)
                }
                ("get_argument", 1) => {
                    let argv = self.eval_siblings(f, &[&args[0]], scope)?;
                    self.call_runtime(f, "mana_rt_init_argument", &argv)
                }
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
            return self.compile_pt_get(f, args, scope);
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
            // `start/0`. The program starts the server before the entry.
            return self.atom_term("ok");
        }
        if module == "ets" {
            return self.compile_ets_bif(f, name, args, scope);
        }
        if module == "application" {
            return self.compile_application_bif(f, name, args, scope);
        }
        if module == "net_kernel" {
            self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
            return self.atom_term(match name {
                "dflag_unicode_io" => "true",
                _ => "ok",
            });
        }
        if module == "zlib" {
            if let Some(v) = self.compile_zlib_bif(f, name, args, scope)? {
                return Ok(v);
            }
        }
        if module == "file" {
            return self.compile_file_bif(f, name, args, scope);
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
            self.compile_raise(f, "error", &args[..2], scope)?;
            return Ok(self.i64t.get_undef());
        }
        if name == "nif_error" {
            self.compile_raise(f, "error", &args[..1], scope)?;
            return Ok(self.i64t.get_undef());
        }

        let mut argv = self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;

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
        let small = |n: u64| self.i64t.const_int((n << 3) | TAG_SMALL, false);
        match (name, argv.len()) {
            ("make_tuple", 2) | ("external_size", 1) => argv.push(self.nil()),
            ("crc32", 1) => argv.insert(0, small(0)),
            ("adler32", 1) => argv.insert(0, small(1)),
            ("time_offset", 0) => argv.push(self.atom_term("native")?),
            _ => {}
        }
        if let Some(symbol) = runtime_bif(name, argv.len()) {
            return self.call_runtime(f, symbol, &argv);
        }
        Err(format!("unsupported BIF {module}:{name}/{}", args.len()))
    }

    /// Compiles a call of a function that is not in `NATIVE_FUNS`.
    fn compile_unsupported_bif(
        &self,
        f: FunctionValue<'ctx>,
        module: &str,
        name: &str,
        args: &[Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        let bif = format!("{module}:{name}/{}", args.len());
        match module {
            "init" => self.emit_missing_call_abort(f, module, name, args.len()),
            // The caller can catch this error.
            "elixir_erl" | "erl_eval" | "beam_lib" | "global" | "global_group" | "net_kernel"
            | "zlib" => {
                self.warn(format!(
                    "{}: call of {bif} stubbed (unsupported BIF)",
                    self.module_name
                ));
                self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
                let reason = self.eternal_pair("unsupported", self.atom_term(&bif)?)?;
                self.emit_raise(f, self.atom_term("error")?, reason)?;
                Ok(self.i64t.get_undef())
            }
            // The rest of the function must compile.
            _ => {
                self.warn(format!(
                    "{}: call of {bif} stubbed (unsupported BIF)",
                    self.module_name
                ));
                self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
                self.emit_call_abort(f, &format!("unsupported BIF {bif}"))
            }
        }
    }
}
