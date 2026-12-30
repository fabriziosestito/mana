use crate::*;

impl<'ctx, 'p> Cg<'ctx, 'p> {
    pub(crate) fn match_pattern(
        &self,
        f: FunctionValue<'ctx>,
        val: IntValue<'ctx>,
        pat: &Pattern,
        scope: &mut Scope<'ctx>,
        fail: BasicBlock<'ctx>,
    ) -> CgResult<()> {
        match pat {
            Pattern::Var(v) => self.bind_var(scope, v, val),
            Pattern::Alias(v, inner) => {
                self.bind_var(scope, v, val)?;
                self.match_pattern(f, val, inner, scope, fail)
            }
            Pattern::Lit(l @ Literal::Big(_)) => {
                let expect = self.compile_literal(l)?;
                let call = self
                    .builder
                    .build_call(
                        self.rt_tt_i64("mana_rt_eq_exact"),
                        &[val.into(), expect.into()],
                        "bigpat",
                    )
                    .map_err(be)?;
                let e = call_result(call)?.into_int_value();
                let ok = self
                    .builder
                    .build_int_compare(IntPredicate::NE, e, self.i64t.const_zero(), "bigpat.ok")
                    .map_err(be)?;
                self.branch_test(f, ok, fail)
            }
            Pattern::Lit(Literal::Float(x)) => {
                let call = self
                    .builder
                    .build_call(
                        self.rt_tt_i64("mana_rt_float_pat"),
                        &[val.into(), self.i64t.const_int(x.to_bits(), false).into()],
                        "fpat",
                    )
                    .map_err(be)?;
                let ok = call_result(call)?.into_int_value();
                let ok = self
                    .builder
                    .build_int_compare(IntPredicate::NE, ok, self.i64t.const_zero(), "fpat.ok")
                    .map_err(be)?;
                self.branch_test(f, ok, fail)
            }
            Pattern::Binary(segs) => self.match_binary(f, val, segs, scope, fail),
            Pattern::Map(pairs) => {
                let is_map = self.kind_test(f, val, |s, header| {
                    let k = s
                        .builder
                        .build_and(header, s.i64t.const_int(0xff, false), "k")
                        .map_err(be)?;
                    s.builder
                        .build_int_compare(
                            IntPredicate::EQ,
                            k,
                            s.i64t.const_int(KIND_MAP, false),
                            "k.m",
                        )
                        .map_err(be)
                })?;
                self.branch_test(f, is_map, fail)?;
                let slot = self.pattern_subject_slot(pat, val)?;
                for (k, sub) in pairs {
                    let key = match self.const_term(f, k)? {
                        Some(key) => key,
                        None => self.compile_value(f, k, scope)?,
                    };
                    let subject = match slot {
                        Some(s) => self.reload(s)?,
                        None => val,
                    };
                    let immediate_key = matches!(k, Expr::Lit(Literal::Atom(_) | Literal::Nil))
                        || matches!(k, Expr::Lit(Literal::Int(v)) if v.unsigned_abs() < (1 << 60));
                    let v = if immediate_key {
                        self.inline_map_get(f, subject, key, fail)?
                    } else {
                        let call = self
                            .builder
                            .build_call(
                                self.rt_tt_i64("mana_rt_map_pat_get"),
                                &[subject.into(), key.into()],
                                "mpat",
                            )
                            .map_err(be)?;
                        let v = call_result(call)?.into_int_value();
                        let hit = self
                            .builder
                            .build_int_compare(IntPredicate::NE, v, self.sentinel(), "mpat.h")
                            .map_err(be)?;
                        self.branch_test(f, hit, fail)?;
                        v
                    };
                    self.match_pattern(f, v, sub, scope, fail)?;
                }
                Ok(())
            }
            Pattern::Lit(l) => {
                let expect = self.compile_literal(l)?;
                let eq = self
                    .builder
                    .build_int_compare(IntPredicate::EQ, val, expect, "lit.eq")
                    .map_err(be)?;
                self.branch_test(f, eq, fail)
            }
            Pattern::Tuple(ps) => {
                let tag = self.tag_of(val)?;
                let is_boxed = self
                    .builder
                    .build_int_compare(IntPredicate::EQ, tag, self.i64t.const_zero(), "is.boxed")
                    .map_err(be)?;
                self.branch_test(f, is_boxed, fail)?;
                let p = self
                    .builder
                    .build_int_to_ptr(val, self.ptrt, "tuple.ptr")
                    .map_err(be)?;
                let header = self.load_word(p, 0)?;
                let want = self
                    .i64t
                    .const_int(((ps.len() as u64) << 8) | KIND_TUPLE, false);
                let hdr_ok = self
                    .builder
                    .build_int_compare(IntPredicate::EQ, header, want, "hdr.ok")
                    .map_err(be)?;
                self.branch_test(f, hdr_ok, fail)?;
                let slot = self.pattern_subject_slot(pat, val)?;
                for (i, sub) in ps.iter().enumerate() {
                    let p = match slot {
                        Some(s) => {
                            let subject = self.reload(s)?;
                            self.builder
                                .build_int_to_ptr(subject, self.ptrt, "tuple.ptr")
                                .map_err(be)?
                        }
                        None => p,
                    };
                    let elem = self.load_word(p, 1 + i as u64)?;
                    self.match_pattern(f, elem, sub, scope, fail)?;
                }
                Ok(())
            }
            Pattern::Cons(h, t) => {
                let tag = self.tag_of(val)?;
                let is_cons = self
                    .builder
                    .build_int_compare(
                        IntPredicate::EQ,
                        tag,
                        self.i64t.const_int(TAG_CONS, false),
                        "is.cons",
                    )
                    .map_err(be)?;
                self.branch_test(f, is_cons, fail)?;
                let addr = self
                    .builder
                    .build_and(val, self.i64t.const_int(!TAG_MASK, false), "cons.addr")
                    .map_err(be)?;
                let p = self
                    .builder
                    .build_int_to_ptr(addr, self.ptrt, "cons.ptr")
                    .map_err(be)?;
                let slot = self.pattern_subject_slot(pat, val)?;
                let head = self.load_word(p, 0)?;
                self.match_pattern(f, head, h, scope, fail)?;
                let p = match slot {
                    Some(s) => {
                        let subject = self.reload(s)?;
                        let addr = self
                            .builder
                            .build_and(subject, self.i64t.const_int(!TAG_MASK, false), "cons.addr")
                            .map_err(be)?;
                        self.builder
                            .build_int_to_ptr(addr, self.ptrt, "cons.ptr")
                            .map_err(be)?
                    }
                    None => p,
                };
                let tail = self.load_word(p, 1)?;
                self.match_pattern(f, tail, t, scope, fail)
            }
        }
    }

    pub(crate) fn pattern_subject_slot(
        &self,
        pat: &Pattern,
        val: IntValue<'ctx>,
    ) -> CgResult<Option<u64>> {
        if !pattern_may_gc(pat) {
            return Ok(None);
        }
        if !self.framed() {
            return Err("internal: allocating pattern in frameless function".into());
        }
        Ok(Some(self.spill(val)?))
    }

    pub(crate) fn match_binary(
        &self,
        f: FunctionValue<'ctx>,
        val: IntValue<'ctx>,
        segs: &[mana_syntax::BinSegment<Box<Pattern>>],
        scope: &mut Scope<'ctx>,
        fail: BasicBlock<'ctx>,
    ) -> CgResult<()> {
        let specs = segs
            .iter()
            .map(|s| parse_seg_spec(&s.spec))
            .collect::<Result<Vec<_>, _>>()?;
        let slot = if specs.iter().any(|s| s.kind.allocates()) {
            if !self.framed() {
                return Err("internal: allocating binary pattern in frameless function".into());
            }
            Some(self.spill(val)?)
        } else {
            None
        };
        let all_const = !specs.iter().any(|s| s.kind.dynamic());
        let rest = specs
            .iter()
            .any(|s| matches!(s.kind, SegKind::Bin { size: SegSize::All }));
        let const_total_bits: u64 = specs
            .iter()
            .map(|s| match s.kind {
                SegKind::Int {
                    size: SegSize::Bytes(n),
                }
                | SegKind::Bin {
                    size: SegSize::Bytes(n),
                }
                | SegKind::Float {
                    size: SegSize::Bytes(n),
                } => 8 * n,
                SegKind::Int {
                    size: SegSize::Bits(b),
                } => b,
                _ => 0,
            })
            .sum();
        let at_least = rest || !all_const;
        if !at_least && !const_total_bits.is_multiple_of(8) {
            self.builder.build_unconditional_branch(fail).map_err(be)?;
            let dead = self.ctx.append_basic_block(f, "bm.dead");
            self.builder.position_at_end(dead);
            return Ok(());
        }
        let const_total: u64 = const_total_bits.div_ceil(8);
        let ok = self.kind_test(f, val, |s, header| {
            let k = s
                .builder
                .build_and(header, s.i64t.const_int(0xff, false), "bl.k")
                .map_err(be)?;
            let k2 = s
                .builder
                .build_or(k, s.i64t.const_int(SUBBIN_BIT, false), "bl.k2")
                .map_err(be)?;
            let is_bin = s
                .builder
                .build_int_compare(
                    IntPredicate::EQ,
                    k2,
                    s.i64t.const_int(KIND_SUBBIN, false),
                    "bl.bin",
                )
                .map_err(be)?;
            let len = s
                .builder
                .build_right_shift(header, s.i64t.const_int(8, false), false, "bl.len")
                .map_err(be)?;
            let want = s.i64t.const_int(const_total, false);
            let lok = s
                .builder
                .build_int_compare(
                    if at_least {
                        IntPredicate::UGE
                    } else {
                        IntPredicate::EQ
                    },
                    len,
                    want,
                    "bl.ok",
                )
                .map_err(be)?;
            s.builder.build_and(is_bin, lok, "bl.and").map_err(be)
        })?;
        self.branch_test(f, ok, fail)?;

        let mut off: IntValue<'ctx> = self.i64t.const_zero();
        let mut prefix_static = true;
        let mut static_bits: u64 = 0;
        for (spec, seg) in specs.iter().zip(segs) {
            if prefix_static
                && !static_bits.is_multiple_of(8)
                && !matches!(
                    spec.kind,
                    SegKind::Int {
                        size: SegSize::Bits(_)
                    }
                )
            {
                return Err("TODO(bitstring): byte segment at a sub-byte offset".into());
            }
            let subject = match slot {
                Some(s) => self.reload(s)?,
                None => val,
            };
            match &spec.kind {
                SegKind::Int { size } => {
                    if let SegSize::Bits(s) = size {
                        if !prefix_static {
                            return Err(
                                "TODO(bitstring): sub-byte segment after dynamic prefix".into()
                            );
                        }
                        let s = *s;
                        let first = static_bits / 8;
                        let last = (static_bits + s - 1) / 8;
                        let base = self.bin_base_addr(f, subject)?;
                        let bp = self
                            .builder
                            .build_int_to_ptr(base, self.ptrt, "bb.p")
                            .map_err(be)?;
                        let mut acc = self.i64t.const_zero();
                        for byte_i in first..=last {
                            let gep = unsafe {
                                self.builder
                                    .build_in_bounds_gep(
                                        self.ctx.i8_type(),
                                        bp,
                                        &[self.i64t.const_int(byte_i, false)],
                                        "bb.g",
                                    )
                                    .map_err(be)?
                            };
                            let b = self
                                .builder
                                .build_load(self.ctx.i8_type(), gep, "bb.b")
                                .map_err(be)?
                                .into_int_value();
                            let w = self
                                .builder
                                .build_int_z_extend(b, self.i64t, "bb.w")
                                .map_err(be)?;
                            let shifted = self
                                .builder
                                .build_left_shift(acc, self.i64t.const_int(8, false), "bb.sh")
                                .map_err(be)?;
                            acc = self.builder.build_or(shifted, w, "bb.acc").map_err(be)?;
                        }
                        let span_bits = (last - first + 1) * 8;
                        let shift = span_bits - (static_bits - first * 8) - s;
                        let down = self
                            .builder
                            .build_right_shift(
                                acc,
                                self.i64t.const_int(shift, false),
                                false,
                                "bb.dn",
                            )
                            .map_err(be)?;
                        let masked = self
                            .builder
                            .build_and(down, self.i64t.const_int((1u64 << s) - 1, false), "bb.msk")
                            .map_err(be)?;
                        let v = self.retag_int(masked)?;
                        self.match_pattern(f, v, &seg.value, scope, fail)?;
                        static_bits += s;
                        if static_bits.is_multiple_of(8) {
                            off = self.i64t.const_int(static_bits / 8, false);
                        }
                        continue;
                    }
                    let nbytes = self.seg_bytes(f, size, scope, fail)?;
                    if let (
                        SegSize::Bytes(n),
                        Pattern::Lit(l @ (Literal::Int(_) | Literal::Big(_))),
                    ) = (size, seg.value.as_ref())
                    {
                        if let Some(bytes) =
                            seg_const_bytes(&Expr::Lit(l.clone()), *n, spec.little)?
                        {
                            if prefix_static && bytes.len() <= 16 {
                                let base = self.bin_base_addr(f, subject)?;
                                let bp = self
                                    .builder
                                    .build_int_to_ptr(base, self.ptrt, "bm.p")
                                    .map_err(be)?;
                                let mut ok = self.ctx.bool_type().const_all_ones();
                                for (j, byte) in bytes.iter().enumerate() {
                                    let idx = self
                                        .builder
                                        .build_int_add(
                                            off,
                                            self.i64t.const_int(j as u64, false),
                                            "bm.i",
                                        )
                                        .map_err(be)?;
                                    let gep = unsafe {
                                        self.builder
                                            .build_in_bounds_gep(
                                                self.ctx.i8_type(),
                                                bp,
                                                &[idx],
                                                "bm.g",
                                            )
                                            .map_err(be)?
                                    };
                                    let b = self
                                        .builder
                                        .build_load(self.ctx.i8_type(), gep, "bm.b")
                                        .map_err(be)?
                                        .into_int_value();
                                    let eq = self
                                        .builder
                                        .build_int_compare(
                                            IntPredicate::EQ,
                                            b,
                                            self.ctx.i8_type().const_int(*byte as u64, false),
                                            "bm.eq",
                                        )
                                        .map_err(be)?;
                                    ok = self.builder.build_and(ok, eq, "bm.and").map_err(be)?;
                                }
                                self.branch_test(f, ok, fail)?;
                                off = self
                                    .builder
                                    .build_int_add(
                                        off,
                                        self.i64t.const_int(bytes.len() as u64, false),
                                        "boff",
                                    )
                                    .map_err(be)?;
                                static_bits += 8 * bytes.len() as u64;
                                continue;
                            }
                            let ptr = self.static_bytes(&bytes)?;
                            let call = self
                                .builder
                                .build_call(
                                    self.rt_fn("mana_rt_bin_match_bytes", || {
                                        self.i64t.fn_type(
                                            &[
                                                BasicMetadataTypeEnum::IntType(self.i64t),
                                                BasicMetadataTypeEnum::IntType(self.i64t),
                                                BasicMetadataTypeEnum::PointerType(self.ptrt),
                                                BasicMetadataTypeEnum::IntType(self.i64t),
                                            ],
                                            false,
                                        )
                                    }),
                                    &[
                                        subject.into(),
                                        off.into(),
                                        ptr.into(),
                                        self.i64t.const_int(bytes.len() as u64, false).into(),
                                    ],
                                    "bmb",
                                )
                                .map_err(be)?;
                            let ok = call_result(call)?.into_int_value();
                            let ok = self
                                .builder
                                .build_int_compare(
                                    IntPredicate::NE,
                                    ok,
                                    self.i64t.const_zero(),
                                    "bmb.ok",
                                )
                                .map_err(be)?;
                            self.branch_test(f, ok, fail)?;
                            off = self
                                .builder
                                .build_int_add(
                                    off,
                                    self.i64t.const_int(bytes.len() as u64, false),
                                    "boff",
                                )
                                .map_err(be)?;
                            static_bits += 8 * bytes.len() as u64;
                            continue;
                        }
                    }
                    if prefix_static && matches!(size, SegSize::Bytes(1)) && !spec.signed {
                        let base = self.bin_base_addr(f, subject)?;
                        let bp = self
                            .builder
                            .build_int_to_ptr(base, self.ptrt, "br.p")
                            .map_err(be)?;
                        let gep = unsafe {
                            self.builder
                                .build_in_bounds_gep(self.ctx.i8_type(), bp, &[off], "br.g")
                                .map_err(be)?
                        };
                        let b = self
                            .builder
                            .build_load(self.ctx.i8_type(), gep, "br.b")
                            .map_err(be)?
                            .into_int_value();
                        let w = self
                            .builder
                            .build_int_z_extend(b, self.i64t, "br.w")
                            .map_err(be)?;
                        let v = self.retag_int(w)?;
                        self.match_pattern(f, v, &seg.value, scope, fail)?;
                        off = self
                            .builder
                            .build_int_add(off, self.i64t.const_int(1, false), "boff")
                            .map_err(be)?;
                        static_bits += 8;
                        continue;
                    }
                    let flags = (spec.little as u64) | ((spec.signed as u64) << 1);
                    let call = self
                        .builder
                        .build_call(
                            self.rt_fn("mana_rt_bin_read_int", || {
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
                            }),
                            &[
                                self.ctx_val().into(),
                                subject.into(),
                                off.into(),
                                nbytes.into(),
                                self.i64t.const_int(flags, false).into(),
                            ],
                            "bri",
                        )
                        .map_err(be)?;
                    let v = call_result(call)?.into_int_value();
                    if !all_const {
                        let ok = self
                            .builder
                            .build_int_compare(IntPredicate::NE, v, self.sentinel(), "bri.ok")
                            .map_err(be)?;
                        self.branch_test(f, ok, fail)?;
                    }
                    self.match_pattern(f, v, &seg.value, scope, fail)?;
                    off = self
                        .builder
                        .build_int_add(off, nbytes, "boff")
                        .map_err(be)?;
                }
                SegKind::Bin { size } => {
                    if matches!(size, SegSize::All) && prefix_static && slot.is_some() {
                        let vp = self.alloc_words(3)?;
                        let subject = self.reload(slot.unwrap())?;
                        let sp = self
                            .builder
                            .build_int_to_ptr(subject, self.ptrt, "brv.p")
                            .map_err(be)?;
                        let header = self
                            .builder
                            .build_load(self.i64t, sp, "brv.h")
                            .map_err(be)?
                            .into_int_value();
                        let total = self
                            .builder
                            .build_right_shift(
                                header,
                                self.i64t.const_int(8, false),
                                false,
                                "brv.tot",
                            )
                            .map_err(be)?;
                        let len = self
                            .builder
                            .build_int_sub(total, off, "brv.len")
                            .map_err(be)?;
                        let (parent, poff) = self.bin_parent_off(f, subject)?;
                        let abs = self
                            .builder
                            .build_int_add(poff, off, "brv.abs")
                            .map_err(be)?;
                        let hdr = self
                            .builder
                            .build_or(
                                self.builder
                                    .build_left_shift(len, self.i64t.const_int(8, false), "brv.l8")
                                    .map_err(be)?,
                                self.i64t.const_int(KIND_SUBBIN, false),
                                "brv.hdr",
                            )
                            .map_err(be)?;
                        self.store_word(vp, 0, hdr)?;
                        self.store_word(vp, 1, parent)?;
                        self.store_word(vp, 2, abs)?;
                        let v = self
                            .builder
                            .build_ptr_to_int(vp, self.i64t, "brv")
                            .map_err(be)?;
                        self.match_pattern(f, v, &seg.value, scope, fail)?;
                        continue;
                    }
                    let len: IntValue<'ctx> = match size {
                        SegSize::All => self.i64t.const_int(WHOLE_BINARY, false),
                        _ => self.seg_bytes(f, size, scope, fail)?,
                    };
                    let call = self
                        .builder
                        .build_call(
                            self.rt_fn("mana_rt_bin_slice", || {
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
                                subject.into(),
                                off.into(),
                                len.into(),
                            ],
                            "brs",
                        )
                        .map_err(be)?;
                    let v = call_result(call)?.into_int_value();
                    let ok = self
                        .builder
                        .build_int_compare(IntPredicate::NE, v, self.sentinel(), "brs.ok")
                        .map_err(be)?;
                    self.branch_test(f, ok, fail)?;
                    self.match_pattern(f, v, &seg.value, scope, fail)?;
                    if !matches!(size, SegSize::All) {
                        off = self.builder.build_int_add(off, len, "boff").map_err(be)?;
                    }
                }
                SegKind::Float { size } => {
                    let nbytes = match size {
                        SegSize::Dyn { size, unit } => {
                            let size = self.compile_value(f, size, scope)?;
                            let unit = self.i64t.const_int(*unit as u64, false);
                            let call = self
                                .builder
                                .build_call(
                                    self.rt_tt_i64("mana_rt_float_segment_match"),
                                    &[size.into(), unit.into()],
                                    "brf.n",
                                )
                                .map_err(be)?;
                            let nbytes = call_result(call)?.into_int_value();
                            let ok = self
                                .builder
                                .build_int_compare(
                                    IntPredicate::SGE,
                                    nbytes,
                                    self.i64t.const_zero(),
                                    "brf.nok",
                                )
                                .map_err(be)?;
                            self.branch_test(f, ok, fail)?;
                            nbytes
                        }
                        _ => self.seg_bytes(f, size, scope, fail)?,
                    };
                    let little = self.i64t.const_int(spec.little as u64, false);
                    let callee = self.rt_fn("mana_rt_bin_read_float", || self.c_fn_type(4));
                    let ctx = self.ctx_val();
                    let call = self
                        .builder
                        .build_call(
                            callee,
                            &[
                                ctx.into(),
                                subject.into(),
                                off.into(),
                                nbytes.into(),
                                little.into(),
                            ],
                            "brf",
                        )
                        .map_err(be)?;
                    let v = call_result(call)?.into_int_value();
                    let ok = self
                        .builder
                        .build_int_compare(IntPredicate::NE, v, self.sentinel(), "brf.ok")
                        .map_err(be)?;
                    self.branch_test(f, ok, fail)?;
                    self.match_pattern(f, v, &seg.value, scope, fail)?;
                    off = self
                        .builder
                        .build_int_add(off, nbytes, "boff")
                        .map_err(be)?;
                }
                SegKind::Utf { width } => {
                    let width = self.i64t.const_int(*width as u64, false);
                    let little = self.i64t.const_int(spec.little as u64, false);
                    let call = self
                        .builder
                        .build_call(
                            self.rt_fn("mana_rt_bin_read_utf", || {
                                self.i64t
                                    .fn_type(&[BasicMetadataTypeEnum::IntType(self.i64t); 4], false)
                            }),
                            &[subject.into(), off.into(), width.into(), little.into()],
                            "bru",
                        )
                        .map_err(be)?;
                    let raw = call_result(call)?.into_int_value();
                    let ok = self
                        .builder
                        .build_int_compare(IntPredicate::SGE, raw, self.i64t.const_zero(), "bru.ok")
                        .map_err(be)?;
                    self.branch_test(f, ok, fail)?;
                    let cp = self
                        .builder
                        .build_and(raw, self.i64t.const_int(0xffff_ffff, false), "bru.cp")
                        .map_err(be)?;
                    let cpt = self.retag_int(cp)?;
                    self.match_pattern(f, cpt, &seg.value, scope, fail)?;
                    let width = self
                        .builder
                        .build_right_shift(raw, self.i64t.const_int(32, false), false, "bru.w")
                        .map_err(be)?;
                    off = self.builder.build_int_add(off, width, "boff").map_err(be)?;
                }
            }
            match &spec.kind {
                SegKind::Int {
                    size: SegSize::Bytes(n),
                }
                | SegKind::Bin {
                    size: SegSize::Bytes(n),
                }
                | SegKind::Float {
                    size: SegSize::Bytes(n),
                } => static_bits += 8 * n,
                _ => prefix_static = false,
            }
        }
        if !rest && !all_const {
            let subject = match slot {
                Some(s) => self.reload(s)?,
                None => val,
            };
            let call = self
                .builder
                .build_call(
                    self.rt_fn("mana_rt_bin_len_check", || {
                        self.i64t.fn_type(
                            &[
                                BasicMetadataTypeEnum::IntType(self.i64t),
                                BasicMetadataTypeEnum::IntType(self.i64t),
                                BasicMetadataTypeEnum::IntType(self.i64t),
                            ],
                            false,
                        )
                    }),
                    &[subject.into(), off.into(), self.i64t.const_zero().into()],
                    "blen.end",
                )
                .map_err(be)?;
            let ok = call_result(call)?.into_int_value();
            let ok = self
                .builder
                .build_int_compare(IntPredicate::NE, ok, self.i64t.const_zero(), "blen.end.ok")
                .map_err(be)?;
            self.branch_test(f, ok, fail)?;
        }
        Ok(())
    }

    pub(crate) fn seg_bytes(
        &self,
        f: FunctionValue<'ctx>,
        size: &SegSize,
        scope: &mut Scope<'ctx>,
        fail: BasicBlock<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        match size {
            SegSize::Bytes(n) => Ok(self.i64t.const_int(*n, false)),
            SegSize::Bits(_) => Err("internal: seg_bytes on sub-byte segment".into()),
            SegSize::All => Err("internal: seg_bytes on rest segment".into()),
            SegSize::Dyn { size, unit } => {
                let v = self.compile_value(f, size, scope)?;
                self.dyn_seg_bytes(f, v, *unit as u64, fail)
            }
        }
    }

    /// The bytes of a segment of `size` units. A size that is not valid goes to
    /// `fail`, or raises badarg without it. A size that is not a whole number of
    /// bytes is valid on BEAM, so it ends the program with a message.
    pub(crate) fn dyn_seg_bytes(
        &self,
        f: FunctionValue<'ctx>,
        size: IntValue<'ctx>,
        unit: u64,
        fail: BasicBlock<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        let check = |ok| self.branch_test(f, ok, fail);
        let tag = self.tag_of(size)?;
        let small = self.i64t.const_int(TAG_SMALL, false);
        let is_int = self
            .builder
            .build_int_compare(IntPredicate::EQ, tag, small, "sz.int")
            .map_err(be)?;
        check(is_int)?;
        let raw = self.untag_int(size)?;
        let bits = self
            .builder
            .build_int_mul(raw, self.i64t.const_int(unit, false), "sz.bits")
            .map_err(be)?;
        // Unsigned, so that it also excludes a negative size.
        let most = self.i64t.const_int((1 << 60) / unit.max(1), false);
        let in_range = self
            .builder
            .build_int_compare(IntPredicate::ULE, raw, most, "sz.range")
            .map_err(be)?;
        check(in_range)?;
        if unit % 8 != 0 {
            let low = self
                .builder
                .build_and(bits, self.i64t.const_int(7, false), "sz.low")
                .map_err(be)?;
            let aligned = self
                .builder
                .build_int_compare(IntPredicate::EQ, low, self.i64t.const_zero(), "sz.al")
                .map_err(be)?;
            let unaligned = self.ctx.append_basic_block(f, "sz.unaligned");
            self.branch_test(f, aligned, unaligned)?;
            let cont = self.builder.get_insert_block().unwrap();
            self.builder.position_at_end(unaligned);
            let callee = self.rt_fn("mana_rt_unaligned_segment", || {
                let bits = BasicMetadataTypeEnum::IntType(self.i64t);
                self.ctx.void_type().fn_type(&[bits], false)
            });
            self.builder
                .build_call(callee, &[bits.into()], "")
                .map_err(be)?;
            self.builder.build_unreachable().map_err(be)?;
            self.builder.position_at_end(cont);
        }
        self.builder
            .build_right_shift(bits, self.i64t.const_int(3, false), false, "sz.bytes")
            .map_err(be)
    }

    pub(crate) fn branch_test(
        &self,
        f: FunctionValue<'ctx>,
        cond: IntValue<'ctx>,
        fail: BasicBlock<'ctx>,
    ) -> CgResult<()> {
        let cont = self.ctx.append_basic_block(f, "m.cont");
        self.builder
            .build_conditional_branch(cond, cont, fail)
            .map_err(be)?;
        self.builder.position_at_end(cont);
        Ok(())
    }
}
