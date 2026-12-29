use crate::*;

impl<'ctx, 'p> Cg<'ctx, 'p> {
    pub(crate) fn bif_process(
        &self,
        f: FunctionValue<'ctx>,
        name: &str,
        argv: &[IntValue<'ctx>],
    ) -> CgResult<Option<IntValue<'ctx>>> {
        let v: CgResult<IntValue<'ctx>> = match (name, argv.len()) {
            ("raise", 3) => {
                // TODO(stacktraces): the code ignores the stacktrace argument.
                let ctx = self.ctx_val();
                self.mem_store(ctx, CTX_EXC_CLASS, argv[0], MemKind::Ctx)?;
                self.mem_store(ctx, CTX_EXC_REASON, argv[1], MemKind::Ctx)?;
                let target = self.unwind_target(f)?;
                self.builder
                    .build_unconditional_branch(target)
                    .map_err(be)?;
                let dead = self.ctx.append_basic_block(f, "raise3.dead");
                self.builder.position_at_end(dead);
                Ok(self.i64t.get_undef())
            }
            ("halt", 0..=2) => {
                let status = argv.first().copied();
                let status = status.unwrap_or(self.i64t.const_int(TAG_SMALL, false));
                let opts = argv.get(1).copied().unwrap_or(self.nil());
                self.call_runtime(f, "mana_rt_halt", &[status, opts])
            }
            ("self", 0) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_p_i64("mana_rt_self"),
                        &[self.ctx_val().into()],
                        "self",
                    )
                    .map_err(be)?;
                Ok(call_result(call)?.into_int_value())
            }
            ("spawn", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_spawn(),
                        &[self.ctx_val().into(), argv[0].into()],
                        "spawn",
                    )
                    .map_err(be)?;
                let pid = call_result(call)?.into_int_value();
                let bad = self
                    .builder
                    .build_int_compare(IntPredicate::EQ, pid, self.i64t.const_zero(), "spawn.bad")
                    .map_err(be)?;
                let bad_bb = self.ctx.append_basic_block(f, "spawn.badarg");
                let ok_bb = self.ctx.append_basic_block(f, "spawn.ok");
                self.builder
                    .build_conditional_branch(bad, bad_bb, ok_bb)
                    .map_err(be)?;
                self.builder.position_at_end(bad_bb);
                let class = self.atom_term("error")?;
                let reason = self.atom_term("badarg")?;
                let ctx = self.ctx_val();
                self.mem_store(ctx, CTX_EXC_CLASS, class, MemKind::Ctx)?;
                self.mem_store(ctx, CTX_EXC_REASON, reason, MemKind::Ctx)?;
                let target = self.unwind_target(f)?;
                self.builder
                    .build_unconditional_branch(target)
                    .map_err(be)?;
                self.builder.position_at_end(ok_bb);
                Ok(pid)
            }
            ("make_ref", 0) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_p_i64("mana_rt_make_ref"),
                        &[self.ctx_val().into()],
                        "r",
                    )
                    .map_err(be)?;
                Ok(call_result(call)?.into_int_value())
            }
            ("link" | "unlink" | "node", 1) => {
                let helper = match name {
                    "link" => "mana_rt_link",
                    "unlink" => "mana_rt_unlink",
                    _ => "mana_rt_node1",
                };
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64(helper),
                        &[self.ctx_val().into(), argv[0].into()],
                        "link",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("monitor", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_monitor"),
                        &[self.ctx_val().into(), argv[0].into(), argv[1].into()],
                        "mref",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("demonitor", 1 | 2) => {
                let opts = argv.get(1).copied().unwrap_or(self.nil());
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_demonitor"),
                        &[self.ctx_val().into(), argv[0].into(), opts.into()],
                        "demon",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("spawn_link", 1) | ("spawn_monitor", 1) => {
                let fname = if name == "spawn_link" {
                    "mana_rt_spawn_link"
                } else {
                    "mana_rt_spawn_monitor"
                };
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64(fname),
                        &[self.ctx_val().into(), argv[0].into()],
                        "sp",
                    )
                    .map_err(be)?;
                let r = call_result(call)?.into_int_value();
                let bad = self
                    .builder
                    .build_int_compare(IntPredicate::EQ, r, self.i64t.const_zero(), "sp.bad")
                    .map_err(be)?;
                let bad_bb = self.ctx.append_basic_block(f, "sp.badarg");
                let ok_bb = self.ctx.append_basic_block(f, "sp.ok");
                self.builder
                    .build_conditional_branch(bad, bad_bb, ok_bb)
                    .map_err(be)?;
                self.builder.position_at_end(bad_bb);
                let class = self.atom_term("error")?;
                let reason = self.atom_term("badarg")?;
                let ctx = self.ctx_val();
                self.mem_store(ctx, CTX_EXC_CLASS, class, MemKind::Ctx)?;
                self.mem_store(ctx, CTX_EXC_REASON, reason, MemKind::Ctx)?;
                let target = self.unwind_target(f)?;
                self.builder
                    .build_unconditional_branch(target)
                    .map_err(be)?;
                self.builder.position_at_end(ok_bb);
                Ok(r)
            }
            ("process_flag", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_fn("mana_rt_process_flag", || {
                            self.i64t.fn_type(
                                &[
                                    BasicMetadataTypeEnum::PointerType(self.ptrt),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                ],
                                false,
                            )
                        }),
                        &[self.ctx_val().into(), argv[0].into(), argv[1].into()],
                        "prev",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("system_flag", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_fn("mana_rt_system_flag", || {
                            self.i64t.fn_type(
                                &[
                                    BasicMetadataTypeEnum::PointerType(self.ptrt),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                ],
                                false,
                            )
                        }),
                        &[self.ctx_val().into(), argv[0].into(), argv[1].into()],
                        "prev",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("exit" | "!" | "send", 2) => {
                let helper = if name == "exit" {
                    "mana_rt_exit2"
                } else {
                    "mana_rt_send"
                };
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64(helper),
                        &[self.ctx_val().into(), argv[0].into(), argv[1].into()],
                        "sig",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("send" | "monitor", 3) => {
                let helper = if name == "send" {
                    "mana_rt_send3"
                } else {
                    "mana_rt_monitor3"
                };
                let callee = self.rt_fn(helper, || {
                    let int = BasicMetadataTypeEnum::IntType(self.i64t);
                    let ctx = BasicMetadataTypeEnum::PointerType(self.ptrt);
                    self.i64t.fn_type(&[ctx, int, int, int], false)
                });
                let call = self
                    .builder
                    .build_call(
                        callee,
                        &[
                            self.ctx_val().into(),
                            argv[0].into(),
                            argv[1].into(),
                            argv[2].into(),
                        ],
                        "sig3",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("apply", 3) | ("apply", 2) => {
                let helper = if argv.len() == 3 {
                    "mana_rt_apply3"
                } else {
                    "mana_rt_apply_fun"
                };
                let mut cargs: Vec<BasicMetadataValueEnum> = vec![self.ctx_val().into()];
                cargs.extend(argv.iter().map(|v| BasicMetadataValueEnum::from(*v)));
                let callee = if argv.len() == 3 {
                    self.rt_fn(helper, || {
                        self.i64t.fn_type(
                            &[
                                BasicMetadataTypeEnum::PointerType(self.ptrt),
                                BasicMetadataTypeEnum::IntType(self.i64t),
                                BasicMetadataTypeEnum::IntType(self.i64t),
                                BasicMetadataTypeEnum::IntType(self.i64t),
                            ],
                            false,
                        )
                    })
                } else {
                    self.rt_ptt_i64(helper)
                };
                let call = self
                    .builder
                    .build_call(callee, &cargs, "apply")
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("spawn_opt", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_spawn_opt_fun"),
                        &[self.ctx_val().into(), argv[0].into(), argv[1].into()],
                        "spawnopt2",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("spawn_link", 3) => {
                let callee = self.rt_fn("mana_rt_spawn_link_mfa", || {
                    let int = BasicMetadataTypeEnum::IntType(self.i64t);
                    let ctx = BasicMetadataTypeEnum::PointerType(self.ptrt);
                    self.i64t.fn_type(&[ctx, int, int, int], false)
                });
                let args = [
                    self.ctx_val().into(),
                    argv[0].into(),
                    argv[1].into(),
                    argv[2].into(),
                ];
                let call = self
                    .builder
                    .build_call(callee, &args, "spawnlink")
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("spawn_opt", 4) | ("spawn", 3) => {
                let callee = self.rt_fn("mana_rt_spawn_opt_mfa", || {
                    self.i64t.fn_type(
                        &[
                            BasicMetadataTypeEnum::PointerType(self.ptrt),
                            BasicMetadataTypeEnum::IntType(self.i64t),
                            BasicMetadataTypeEnum::IntType(self.i64t),
                            BasicMetadataTypeEnum::IntType(self.i64t),
                            BasicMetadataTypeEnum::IntType(self.i64t),
                        ],
                        false,
                    )
                });
                let opts = if name == "spawn_opt" {
                    argv[3]
                } else {
                    self.nil()
                };
                let call = self
                    .builder
                    .build_call(
                        callee,
                        &[
                            self.ctx_val().into(),
                            argv[0].into(),
                            argv[1].into(),
                            argv[2].into(),
                            opts.into(),
                        ],
                        "spawnopt",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            _ => return Ok(None),
        };
        v.map(Some)
    }

    pub(crate) fn bif_pdict_timers(
        &self,
        f: FunctionValue<'ctx>,
        name: &str,
        argv: &[IntValue<'ctx>],
    ) -> CgResult<Option<IntValue<'ctx>>> {
        let v: CgResult<IntValue<'ctx>> = match (name, argv.len()) {
            ("put", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_pd_put"),
                        &[self.ctx_val().into(), argv[0].into(), argv[1].into()],
                        "pdput",
                    )
                    .map_err(be)?;
                Ok(call_result(call)?.into_int_value())
            }
            ("get", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_pd_get"),
                        &[self.ctx_val().into(), argv[0].into()],
                        "pdget",
                    )
                    .map_err(be)?;
                Ok(call_result(call)?.into_int_value())
            }
            ("erase", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_pd_erase"),
                        &[self.ctx_val().into(), argv[0].into()],
                        "pderase",
                    )
                    .map_err(be)?;
                Ok(call_result(call)?.into_int_value())
            }
            ("get", 0) => {
                let callee = self.rt_fn("mana_rt_pd_get_all", || {
                    self.i64t
                        .fn_type(&[BasicMetadataTypeEnum::PointerType(self.ptrt)], false)
                });
                let call = self
                    .builder
                    .build_call(callee, &[self.ctx_val().into()], "pdall")
                    .map_err(be)?;
                Ok(call_result(call)?.into_int_value())
            }
            ("register", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_register"),
                        &[self.ctx_val().into(), argv[0].into(), argv[1].into()],
                        "reg",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("whereis", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_whereis"),
                        &[self.ctx_val().into(), argv[0].into()],
                        "whereis",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("unregister", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_unregister"),
                        &[self.ctx_val().into(), argv[0].into()],
                        "unreg",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("process_info", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_process_info2"),
                        &[self.ctx_val().into(), argv[0].into(), argv[1].into()],
                        "pinfo",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("send_after", 3 | 4) | ("start_timer", 3 | 4) => {
                let opts = argv.get(3).copied().unwrap_or_else(|| self.nil());
                let callee = self.rt_fn("mana_rt_send_after", || {
                    self.i64t.fn_type(
                        &[
                            BasicMetadataTypeEnum::PointerType(self.ptrt),
                            BasicMetadataTypeEnum::IntType(self.i64t),
                            BasicMetadataTypeEnum::IntType(self.i64t),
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
                            argv[0].into(),
                            argv[1].into(),
                            argv[2].into(),
                            opts.into(),
                            self.i64t
                                .const_int((name == "start_timer") as u64, false)
                                .into(),
                        ],
                        "sendafter",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("cancel_timer", 1 | 2) => {
                let opts = argv.get(1).copied().unwrap_or_else(|| self.nil());
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_cancel_timer"),
                        &[self.ctx_val().into(), argv[0].into(), opts.into()],
                        "canceltimer",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("monotonic_time", 0)
            | ("monotonic_time", 1)
            | ("system_time", 0)
            | ("system_time", 1) => {
                let helper = if name == "monotonic_time" {
                    "mana_rt_monotonic_time"
                } else {
                    "mana_rt_system_time"
                };
                let unit = if argv.len() == 1 {
                    argv[0]
                } else {
                    self.atom_term("native")?
                };
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64(helper),
                        &[self.ctx_val().into(), unit.into()],
                        "time",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("convert_time_unit", 3) => {
                let callee = self.rt_fn("mana_rt_convert_time_unit", || {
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
                            argv[0].into(),
                            argv[1].into(),
                            argv[2].into(),
                        ],
                        "ctu",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            _ => return Ok(None),
        };
        v.map(Some)
    }

    pub(crate) fn bif_system(
        &self,
        f: FunctionValue<'ctx>,
        name: &str,
        argv: &[IntValue<'ctx>],
    ) -> CgResult<Option<IntValue<'ctx>>> {
        let v: CgResult<IntValue<'ctx>> = match (name, argv.len()) {
            ("get_module_info", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_get_module_info"),
                        &[self.ctx_val().into(), argv[0].into(), argv[1].into()],
                        "gmi",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("get_module_info", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_get_module_info_all"),
                        &[self.ctx_val().into(), argv[0].into()],
                        "gmi",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("module_loaded", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_module_loaded"),
                        &[self.ctx_val().into(), argv[0].into()],
                        "mld",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("unique_integer", 0) | ("unique_integer", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_p_i64("mana_rt_unique_integer"),
                        &[self.ctx_val().into()],
                        "uniq",
                    )
                    .map_err(be)?;
                Ok(call_result(call)?.into_int_value())
            }
            ("get_keys", 0) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_p_i64("mana_rt_pd_keys"),
                        &[self.ctx_val().into()],
                        "pdkeys",
                    )
                    .map_err(be)?;
                Ok(call_result(call)?.into_int_value())
            }
            ("hibernate", 0) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_p_i64("mana_rt_hibernate0"),
                        &[self.ctx_val().into()],
                        "hib0",
                    )
                    .map_err(be)?;
                Ok(call_result(call)?.into_int_value())
            }
            ("hibernate", 3) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_fn("mana_rt_hibernate", || {
                            self.i64t.fn_type(
                                &[
                                    BasicMetadataTypeEnum::PointerType(self.ptrt),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                ],
                                false,
                            )
                        }),
                        &[
                            self.ctx_val().into(),
                            argv[0].into(),
                            argv[1].into(),
                            argv[2].into(),
                        ],
                        "hib",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("is_record", 3) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_fn("mana_rt_is_record", || {
                            self.i64t.fn_type(
                                &[
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                    BasicMetadataTypeEnum::IntType(self.i64t),
                                ],
                                false,
                            )
                        }),
                        &[argv[0].into(), argv[1].into(), argv[2].into()],
                        "isrec",
                    )
                    .map_err(be)?;
                Ok(call_result(call)?.into_int_value())
            }
            ("fun_info", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_fun_info_list"),
                        &[self.ctx_val().into(), argv[0].into()],
                        "funinfo",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("fun_info", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_fun_info"),
                        &[self.ctx_val().into(), argv[0].into(), argv[1].into()],
                        "funinfo",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("fun_info_mfa", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_fun_info_mfa"),
                        &[self.ctx_val().into(), argv[0].into()],
                        "fmfa",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("is_process_alive", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_is_process_alive"),
                        &[self.ctx_val().into(), argv[0].into()],
                        "alive",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("make_fun", 3) => {
                let callee = self.rt_fn("mana_rt_make_fun", || {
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
                            argv[0].into(),
                            argv[1].into(),
                            argv[2].into(),
                        ],
                        "mkfun",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("function_exported", 3) => {
                let callee = self.rt_fn("mana_rt_function_exported", || {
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
                            argv[0].into(),
                            argv[1].into(),
                            argv[2].into(),
                        ],
                        "fexp",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("system_info", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_system_info"),
                        &[self.ctx_val().into(), argv[0].into()],
                        "sysinfo",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("memory", 0) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_fn("mana_rt_memory", || {
                            self.i64t
                                .fn_type(&[BasicMetadataTypeEnum::PointerType(self.ptrt)], false)
                        }),
                        &[self.ctx_val().into()],
                        "mem",
                    )
                    .map_err(be)?;
                Ok(call_result(call)?.into_int_value())
            }
            ("statistics", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_statistics"),
                        &[self.ctx_val().into(), argv[0].into()],
                        "stats",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("garbage_collect", 0) => self.atom_term("true"),
            ("garbage_collect", 1) => self.atom_term("true"),
            ("localtime_to_universaltime", 1) => {
                let is_dst = self.atom_term("undefined")?;
                self.call_runtime(f, "mana_rt_localtime_to_universaltime", &[argv[0], is_dst])
            }
            // There is no DTrace.
            ("dt_spread_tag" | "dt_restore_tag", 1) => self.atom_term("true"),
            ("is_port", 1) => self.atom_term("false"),
            ("node", 0) => self.atom_term("nonode@nohost"),
            ("nodes", 0) | ("nodes", 1) => Ok(self.nil()),
            ("is_alive", 0) => self.atom_term("false"),
            _ => return Ok(None),
        };
        v.map(Some)
    }
}
