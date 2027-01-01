use crate::*;

pub(crate) fn lit_key_ord(a: &Literal, b: &Literal) -> std::cmp::Ordering {
    fn rank(l: &Literal) -> u8 {
        match l {
            Literal::Int(_) => 0,
            Literal::Atom(_) => 1,
            Literal::Nil => 2,
            _ => unreachable!("non-immediate literal map key"),
        }
    }
    match (a, b) {
        (Literal::Int(x), Literal::Int(y)) => x.cmp(y),
        (Literal::Atom(x), Literal::Atom(y)) => x.as_bytes().cmp(y.as_bytes()),
        _ => rank(a).cmp(&rank(b)),
    }
}

impl<'ctx, 'p> Cg<'ctx, 'p> {
    /// A map literal above `MAP_FLAT_MAX` with constant keys and mostly constant
    /// values. The program builds the tree of the constants once, because the hash
    /// of a key is not known here, and then puts the other values in it.
    pub(crate) fn large_literal_map(
        &self,
        f: FunctionValue<'ctx>,
        pairs: &[(Expr, MapAssoc, Expr)],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<Option<IntValue<'ctx>>> {
        let n = pairs.len();
        let others: Vec<_> = pairs.iter().filter(|p| !is_static_term(&p.2)).collect();
        // The put of a pair costs about as much as four pairs of a new map.
        if n <= MAP_FLAT_MAX
            || 4 * others.len() > n
            || !pairs.iter().all(|(k, _, _)| is_static_term(k))
        {
            return Ok(None);
        }
        let constant = |e| self.const_term(f, e);
        let mut words = vec![self.i64t.const_int(((n as u64) << 8) | KIND_MAP, false)];
        for (k, _, _) in pairs {
            words.push(constant(k)?.expect("a static key"));
        }
        // Equal constants are the same global.
        if words[1..].iter().collect::<HashSet<_>>().len() != n {
            return Ok(None);
        }
        for (_, _, v) in pairs {
            words.push(constant(v)?.unwrap_or_else(|| self.nil()));
        }
        let flat = self.const_boxed("mana_map_pairs", &words, 0);
        let mut map = self.map_built_once(f, flat)?;
        let values: Vec<&Expr> = others.iter().map(|(_, _, v)| v).collect();
        let slots = self.eval_all_rooted(f, &values, scope)?;
        for ((k, _, _), slot) in others.iter().zip(&slots) {
            let key = constant(k)?.expect("a static key");
            let value = self.rooted_get(slot)?;
            let word = BasicMetadataTypeEnum::IntType(self.i64t);
            let put = self.rt_fn("mana_rt_map_put", || {
                let ctx = BasicMetadataTypeEnum::PointerType(self.ptrt);
                self.i64t.fn_type(&[ctx, word, word, word], false)
            });
            let args = [self.ctx_val().into(), key.into(), value.into(), map.into()];
            let call = self.builder.build_call(put, &args, "map").map_err(be)?;
            map = call_result(call)?.into_int_value();
        }
        Ok(Some(map))
    }

    /// The map of the constant `flat`. It is in no heap, so it never moves.
    fn map_built_once(
        &self,
        f: FunctionValue<'ctx>,
        flat: IntValue<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        let cache = self.module.add_global(self.i64t, None, "mana_map_cache");
        cache.set_initializer(&self.i64t.const_zero());
        cache.set_alignment(8);
        cache.set_linkage(Linkage::Internal);
        let cache = cache.as_pointer_value();
        let load = self.builder.build_load(self.i64t, cache, "map.cached");
        let cached = load.map_err(be)?.into_int_value();
        let load = cached.as_instruction().expect("a load");
        load.set_alignment(8).map_err(|e| e.to_string())?;
        // It makes the words of the tree visible that another scheduler wrote.
        load.set_atomic_ordering(AtomicOrdering::Acquire)
            .map_err(|e| e.to_string())?;
        let before = self.builder.get_insert_block().unwrap();
        let build = self.ctx.append_basic_block(f, "map.build");
        let done = self.ctx.append_basic_block(f, "map.built");
        let is_new = self
            .builder
            .build_int_compare(IntPredicate::EQ, cached, self.i64t.const_zero(), "map.new")
            .map_err(be)?;
        self.builder
            .build_conditional_branch(is_new, build, done)
            .map_err(be)?;
        self.builder.position_at_end(build);
        let callee = self.rt_fn("mana_rt_map_literal", || {
            let cache = BasicMetadataTypeEnum::PointerType(self.ptrt);
            let flat = BasicMetadataTypeEnum::IntType(self.i64t);
            self.i64t.fn_type(&[cache, flat], false)
        });
        let call = self
            .builder
            .build_call(callee, &[cache.into(), flat.into()], "map")
            .map_err(be)?;
        let built = call_result(call)?.into_int_value();
        self.builder.build_unconditional_branch(done).map_err(be)?;
        self.builder.position_at_end(done);
        let phi = self.builder.build_phi(self.i64t, "map").map_err(be)?;
        phi.add_incoming(&[(&cached, before), (&built, build)]);
        Ok(phi.as_basic_value().into_int_value())
    }

    /// Whether `t` is a map in one of the two forms.
    pub(crate) fn is_map(
        &self,
        f: FunctionValue<'ctx>,
        t: IntValue<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        self.kind_test(f, t, |s, header| {
            let kind = s
                .builder
                .build_and(header, s.i64t.const_int(0xff & !MAP_TREE_BIT, false), "k")
                .map_err(be)?;
            s.builder
                .build_int_compare(
                    IntPredicate::EQ,
                    kind,
                    s.i64t.const_int(KIND_MAP, false),
                    "k.m",
                )
                .map_err(be)
        })
    }

    /// Whether the header of a map is that of a large one.
    fn is_tree(&self, header: IntValue<'ctx>) -> CgResult<IntValue<'ctx>> {
        let bit = self
            .builder
            .build_and(header, self.i64t.const_int(MAP_TREE_BIT, false), "map.tree")
            .map_err(be)?;
        self.builder
            .build_int_compare(IntPredicate::NE, bit, self.i64t.const_zero(), "map.large")
            .map_err(be)
    }

    /// The value of a key that is an immediate term.
    pub(crate) fn inline_map_get(
        &self,
        f: FunctionValue<'ctx>,
        subject: IntValue<'ctx>,
        key: IntValue<'ctx>,
        fail: BasicBlock<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        let p = self
            .builder
            .build_int_to_ptr(subject, self.ptrt, "map.ptr")
            .map_err(be)?;
        let header = self.load_word(p, 0)?;
        let n = self
            .builder
            .build_right_shift(header, self.i64t.const_int(8, false), false, "map.n")
            .map_err(be)?;
        let large = self.is_tree(header)?;
        let entry = self.builder.get_insert_block().unwrap();
        let tree = self.ctx.append_basic_block(f, "mg.tree");
        let found = self.ctx.append_basic_block(f, "mg.found");
        let head = self.ctx.append_basic_block(f, "mg.head");
        let body = self.ctx.append_basic_block(f, "mg.body");
        let next = self.ctx.append_basic_block(f, "mg.next");
        let hit = self.ctx.append_basic_block(f, "mg.hit");
        self.builder
            .build_conditional_branch(large, tree, head)
            .map_err(be)?;

        self.builder.position_at_end(tree);
        let call = self
            .builder
            .build_call(
                self.rt_tt_i64("mana_rt_map_pat_get"),
                &[subject.into(), key.into()],
                "mg.large",
            )
            .map_err(be)?;
        let from_tree = call_result(call)?.into_int_value();
        let miss = self
            .builder
            .build_int_compare(IntPredicate::EQ, from_tree, self.sentinel(), "mg.miss")
            .map_err(be)?;
        self.builder
            .build_conditional_branch(miss, fail, found)
            .map_err(be)?;

        self.builder.position_at_end(head);
        let i = self.builder.build_phi(self.i64t, "mg.i").map_err(be)?;
        i.add_incoming(&[(&self.i64t.const_zero(), entry)]);
        let iv = i.as_basic_value().into_int_value();
        let done = self
            .builder
            .build_int_compare(IntPredicate::UGE, iv, n, "mg.done")
            .map_err(be)?;
        self.builder
            .build_conditional_branch(done, fail, body)
            .map_err(be)?;

        self.builder.position_at_end(body);
        let one = self.i64t.const_int(1, false);
        let koff = self.builder.build_int_add(one, iv, "mg.ko").map_err(be)?;
        let kptr = unsafe {
            self.builder
                .build_in_bounds_gep(self.i64t, p, &[koff], "mg.kp")
                .map_err(be)?
        };
        let kw = self
            .builder
            .build_load(self.i64t, kptr, "mg.k")
            .map_err(be)?
            .into_int_value();
        let eq = self
            .builder
            .build_int_compare(IntPredicate::EQ, kw, key, "mg.eq")
            .map_err(be)?;
        self.builder
            .build_conditional_branch(eq, hit, next)
            .map_err(be)?;

        self.builder.position_at_end(next);
        let inext = self.builder.build_int_add(iv, one, "mg.inc").map_err(be)?;
        i.add_incoming(&[(&inext, next)]);
        self.builder.build_unconditional_branch(head).map_err(be)?;

        self.builder.position_at_end(hit);
        let voff = self
            .builder
            .build_int_add(
                self.builder.build_int_add(one, n, "mg.vb").map_err(be)?,
                iv,
                "mg.vo",
            )
            .map_err(be)?;
        let vptr = unsafe {
            self.builder
                .build_in_bounds_gep(self.i64t, p, &[voff], "mg.vp")
                .map_err(be)?
        };
        let from_flat = self
            .builder
            .build_load(self.i64t, vptr, "mg.v")
            .map_err(be)?;
        self.builder.build_unconditional_branch(found).map_err(be)?;

        self.builder.position_at_end(found);
        let v = self.builder.build_phi(self.i64t, "mg.r").map_err(be)?;
        v.add_incoming(&[(&from_tree, tree), (&from_flat, hit)]);
        Ok(v.as_basic_value().into_int_value())
    }

    pub(crate) fn compile_maps_bif(
        &self,
        f: FunctionValue<'ctx>,
        name: &str,
        args: &[Expr],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        let argv = self.eval_siblings(f, &args.iter().collect::<Vec<_>>(), scope)?;
        let ctxv: BasicMetadataValueEnum = self.ctx_val().into();
        match (name, argv.len()) {
            ("get", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_map_get"),
                        &[ctxv, argv[0].into(), argv[1].into()],
                        "mg",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("find", 2) => {
                self.guard_map(f, argv[1])?;
                let call = self
                    .builder
                    .build_call(
                        self.rt_tt_i64("mana_rt_map_pat_get"),
                        &[argv[1].into(), argv[0].into()],
                        "mf",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                let miss = self
                    .builder
                    .build_int_compare(IntPredicate::EQ, v, self.sentinel(), "mf.m")
                    .map_err(be)?;
                let hit_bb = self.ctx.append_basic_block(f, "mf.hit");
                let miss_bb = self.ctx.append_basic_block(f, "mf.miss");
                let merge = self.ctx.append_basic_block(f, "mf.merge");
                self.builder
                    .build_conditional_branch(miss, miss_bb, hit_bb)
                    .map_err(be)?;
                self.builder.position_at_end(hit_bb);
                let vslot = if self.framed() {
                    Some(self.spill(v)?)
                } else {
                    None
                };
                let p = self.alloc_words(3)?;
                self.store_word(p, 0, self.i64t.const_int((2 << 8) | KIND_TUPLE, false))?;
                let ok_atom = self.atom_term("ok")?;
                self.store_word(p, 1, ok_atom)?;
                let v2 = match vslot {
                    Some(s) => self.reload(s)?,
                    None => v,
                };
                self.store_word(p, 2, v2)?;
                let tup = self
                    .builder
                    .build_ptr_to_int(p, self.i64t, "mf.t")
                    .map_err(be)?;
                let hit_end = self.builder.get_insert_block().unwrap();
                self.builder.build_unconditional_branch(merge).map_err(be)?;
                self.builder.position_at_end(miss_bb);
                let err_atom = self.atom_term("error")?;
                self.builder.build_unconditional_branch(merge).map_err(be)?;
                self.builder.position_at_end(merge);
                let phi = self.builder.build_phi(self.i64t, "mf.v").map_err(be)?;
                phi.add_incoming(&[(&tup, hit_end), (&err_atom, miss_bb)]);
                Ok(phi.as_basic_value().into_int_value())
            }
            ("put", 3) => {
                let callee = self.rt_fn("mana_rt_map_put", || {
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
                        &[ctxv, argv[0].into(), argv[1].into(), argv[2].into()],
                        "mp",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("is_key", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_map_is_key"),
                        &[ctxv, argv[0].into(), argv[1].into()],
                        "mk",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("remove", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_map_remove"),
                        &[ctxv, argv[0].into(), argv[1].into()],
                        "mr",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("merge", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_map_merge"),
                        &[ctxv, argv[0].into(), argv[1].into()],
                        "mm",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("from_list", 1) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_pt_i64("mana_rt_map_from_list"),
                        &[ctxv, argv[0].into()],
                        "mfl",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("from_keys", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_map_from_keys"),
                        &[ctxv, argv[0].into(), argv[1].into()],
                        "mfk",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("keys", 1) | ("values", 1) => {
                let callee = self.rt_fn("mana_rt_map_keys", || {
                    self.i64t.fn_type(
                        &[
                            BasicMetadataTypeEnum::PointerType(self.ptrt),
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
                            self.i64t.const_int((name == "values") as u64, false).into(),
                        ],
                        "mkeys",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("update", 3) => {
                let callee = self.rt_fn("mana_rt_maps_update", || {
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
                        "mupd",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            ("take", 2) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_ptt_i64("mana_rt_map_take"),
                        &[self.ctx_val().into(), argv[0].into(), argv[1].into()],
                        "mtake",
                    )
                    .map_err(be)?;
                let v = call_result(call)?.into_int_value();
                self.check_exc(f, v)
            }
            _ => Err(format!("unsupported BIF maps:{}/{}", name, argv.len())),
        }
    }

    /// Raises `{badmap, M}` when `m` is not a map.
    fn guard_map(&self, f: FunctionValue<'ctx>, m: IntValue<'ctx>) -> CgResult<()> {
        let is_map = self.is_map(f, m)?;
        let bad = self.ctx.append_basic_block(f, "badmap");
        let cont = self.ctx.append_basic_block(f, "ok");
        self.builder
            .build_conditional_branch(is_map, cont, bad)
            .map_err(be)?;
        self.builder.position_at_end(bad);
        self.builder
            .build_call(
                self.rt_pt_i64("mana_rt_raise_badmap"),
                &[self.ctx_val().into(), m.into()],
                "",
            )
            .map_err(be)?;
        let target = self.unwind_target(f)?;
        self.builder
            .build_unconditional_branch(target)
            .map_err(be)?;
        self.builder.position_at_end(cont);
        Ok(())
    }

    pub(crate) fn map_size_of(
        &self,
        f: FunctionValue<'ctx>,
        m: IntValue<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        self.guard_map(f, m)?;
        let p = self
            .builder
            .build_int_to_ptr(m, self.ptrt, "ms.p")
            .map_err(be)?;
        let header = self.load_word(p, 0)?;
        let large = self.is_tree(header)?;
        // The size of a large map is the word after the header. A flat map can have
        // no such word, and its size is in the header.
        let at = self
            .builder
            .build_int_z_extend(large, self.i64t, "ms.at")
            .map_err(be)?;
        let word = unsafe {
            self.builder
                .build_in_bounds_gep(self.i64t, p, &[at], "ms.wp")
                .map_err(be)?
        };
        let word = self
            .builder
            .build_load(self.i64t, word, "ms.w")
            .map_err(be)?
            .into_int_value();
        let n = self
            .builder
            .build_right_shift(word, self.i64t.const_int(8, false), false, "ms.n")
            .map_err(be)?;
        let n = self.retag_int(n)?;
        Ok(self
            .builder
            .build_select(large, word, n, "ms.size")
            .map_err(be)?
            .into_int_value())
    }
}
