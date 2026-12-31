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
        let all_const = specs.iter().all(|s| s.kind.const_bits().is_some());
        let rest = specs.iter().any(|s| {
            matches!(
                s.kind,
                SegKind::Bin {
                    size: SegSize::All { .. }
                }
            )
        });
        let const_total_bits: u64 = specs.iter().filter_map(|s| s.kind.const_bits()).sum();
        let at_least = rest || !all_const;
        if !at_least && !const_total_bits.is_multiple_of(8) {
            self.builder.build_unconditional_branch(fail).map_err(be)?;
            let dead = self.ctx.append_basic_block(f, "bm.dead");
            // The clause still needs its variables.
            self.builder.position_at_end(dead);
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

        // In bits. It never goes past the end of the binary.
        let mut off: IntValue<'ctx> = self.i64t.const_zero();
        // The value of `off`, while all segments have a constant size.
        let mut static_off = Some(0);
        let mut phase = BitPhase::START;
        for (spec, seg) in specs.iter().zip(segs) {
            let subject = match slot {
                Some(s) => self.reload(s)?,
                None => val,
            };
            let little = self.i64t.const_int(spec.little as u64, false);
            let (value, bits) = match &spec.kind {
                SegKind::Int { size } => {
                    let bits = self.seg_bits(f, size, scope, fail)?;
                    let literal = match (size, seg.value.as_ref()) {
                        (SegSize::Bits(n), Pattern::Lit(l)) if n % 8 == 0 => {
                            seg_const_bytes(&Expr::Lit(l.clone()), n / 8, spec.little)?
                        }
                        _ => None,
                    };
                    if let (Some(bytes), BitPhase::START) = (literal, phase) {
                        self.match_literal_bytes(f, subject, (static_off, off), &bytes, fail)?;
                        (None, bits)
                    } else {
                        let loaded = match (static_off, size) {
                            (Some(start), SegSize::Bits(n)) => {
                                self.load_bits(f, subject, spec, start, *n)?
                            }
                            _ => None,
                        };
                        let v = match loaded {
                            Some(v) => v,
                            None => {
                                let flags = (spec.little as u64) | ((spec.signed as u64) << 1);
                                let flags = self.i64t.const_int(flags, false);
                                let args = [subject, off, bits, flags];
                                let v = self.call_ctx("mana_rt_bin_read_int", &args)?;
                                if !all_const {
                                    self.branch_value(f, v, fail)?;
                                }
                                v
                            }
                        };
                        (Some(v), bits)
                    }
                }
                SegKind::Bin {
                    size: SegSize::All { unit },
                } => {
                    let left = self.bits_after(subject, off)?;
                    if phase != BitPhase::START || unit % 8 != 0 || *unit > 8 {
                        self.check_rest(f, left, phase, *unit, fail)?;
                    }
                    let v = match static_off {
                        Some(start) if start % 8 == 0 => {
                            self.view_rest(f, slot.unwrap(), start / 8)?
                        }
                        _ => {
                            let v = self.call_ctx("mana_rt_bin_segment", &[subject, off, left])?;
                            self.branch_value(f, v, fail)?;
                            v
                        }
                    };
                    (Some(v), left)
                }
                SegKind::Bin { size } => {
                    let bits = self.seg_bits(f, size, scope, fail)?;
                    if matches!(size, SegSize::Dyn { unit, .. } if unit % 8 != 0) {
                        let left = self.bits_after(subject, off)?;
                        let fits = self
                            .builder
                            .build_int_compare(IntPredicate::ULE, bits, left, "brs.fits")
                            .map_err(be)?;
                        self.branch_test(f, fits, fail)?;
                        self.check_whole(f, bits)?;
                    }
                    let v = self.call_ctx("mana_rt_bin_segment", &[subject, off, bits])?;
                    self.branch_value(f, v, fail)?;
                    (Some(v), bits)
                }
                SegKind::Float { size } => {
                    let bits = match size {
                        SegSize::Dyn { size, unit } => {
                            let size = self.compile_value(f, size, scope)?;
                            let unit = self.i64t.const_int(*unit, false);
                            let bits =
                                self.call_leaf("mana_rt_float_segment_match", &[size, unit])?;
                            self.branch_not_negative(f, bits, fail)?;
                            bits
                        }
                        _ => self.seg_bits(f, size, scope, fail)?,
                    };
                    let args = [subject, off, bits, little];
                    let v = self.call_ctx("mana_rt_bin_read_float", &args)?;
                    self.branch_value(f, v, fail)?;
                    (Some(v), bits)
                }
                SegKind::Utf { width } => {
                    let width = self.i64t.const_int(*width as u64, false);
                    let raw =
                        self.call_leaf("mana_rt_bin_read_utf", &[subject, off, width, little])?;
                    self.branch_not_negative(f, raw, fail)?;
                    let cp = self
                        .builder
                        .build_and(raw, self.i64t.const_int(0xffff_ffff, false), "bru.cp")
                        .map_err(be)?;
                    let bits = self
                        .builder
                        .build_right_shift(raw, self.i64t.const_int(32, false), false, "bru.w")
                        .map_err(be)?;
                    (Some(self.retag_int(cp)?), bits)
                }
            };
            if let Some(v) = value {
                self.match_pattern(f, v, &seg.value, scope, fail)?;
            }
            off = self.builder.build_int_add(off, bits, "boff").map_err(be)?;
            static_off = static_off
                .zip(spec.kind.const_bits())
                .map(|(start, bits)| start + bits);
            phase = phase.after(&spec.kind);
        }
        if !rest && !all_const {
            let subject = match slot {
                Some(s) => self.reload(s)?,
                None => val,
            };
            let left = self.bits_after(subject, off)?;
            let ok = self
                .builder
                .build_int_compare(IntPredicate::EQ, left, self.i64t.const_zero(), "blen.end")
                .map_err(be)?;
            self.branch_test(f, ok, fail)?;
        }
        Ok(())
    }

    /// The bits of `subject` from `off` to the end.
    fn bits_after(&self, subject: IntValue<'ctx>, off: IntValue<'ctx>) -> CgResult<IntValue<'ctx>> {
        let p = self
            .builder
            .build_int_to_ptr(subject, self.ptrt, "blen.p")
            .map_err(be)?;
        let header = self
            .builder
            .build_load(self.i64t, p, "blen.h")
            .map_err(be)?
            .into_int_value();
        let bytes = self
            .builder
            .build_right_shift(header, self.i64t.const_int(8, false), false, "blen.bytes")
            .map_err(be)?;
        let bits = self
            .builder
            .build_left_shift(bytes, self.i64t.const_int(3, false), "blen.bits")
            .map_err(be)?;
        self.builder
            .build_int_sub(bits, off, "blen.left")
            .map_err(be)
    }

    /// The view of `subject` from the byte `start`. The match has already
    /// checked that the binary is long enough.
    fn view_rest(&self, f: FunctionValue<'ctx>, slot: u64, start: u64) -> CgResult<IntValue<'ctx>> {
        let vp = self.alloc_words(3)?;
        let subject = self.reload(slot)?;
        let bits = self.bits_after(subject, self.i64t.const_int(8 * start, false))?;
        // The length is in bytes and starts at bit 8 of the header.
        let len = self
            .builder
            .build_left_shift(bits, self.i64t.const_int(5, false), "brv.l8")
            .map_err(be)?;
        let hdr = self
            .builder
            .build_or(len, self.i64t.const_int(KIND_SUBBIN, false), "brv.hdr")
            .map_err(be)?;
        let (parent, poff) = self.bin_parent_off(f, subject)?;
        let abs = self
            .builder
            .build_int_add(poff, self.i64t.const_int(start, false), "brv.abs")
            .map_err(be)?;
        self.store_word(vp, 0, hdr)?;
        self.store_word(vp, 1, parent)?;
        self.store_word(vp, 2, abs)?;
        self.builder
            .build_ptr_to_int(vp, self.i64t, "brv")
            .map_err(be)
    }

    /// The byte at `index` as a word.
    fn load_byte(&self, base: PointerValue<'ctx>, index: u64) -> CgResult<IntValue<'ctx>> {
        let gep = unsafe {
            self.builder
                .build_in_bounds_gep(
                    self.ctx.i8_type(),
                    base,
                    &[self.i64t.const_int(index, false)],
                    "bb.g",
                )
                .map_err(be)?
        };
        let b = self
            .builder
            .build_load(self.ctx.i8_type(), gep, "bb.b")
            .map_err(be)?
            .into_int_value();
        self.builder
            .build_int_z_extend(b, self.i64t, "bb.w")
            .map_err(be)
    }

    /// The integer of `bits` bits at the bit `start`, or None if the runtime must
    /// read it. The match has already checked that the binary is long enough.
    fn load_bits(
        &self,
        f: FunctionValue<'ctx>,
        subject: IntValue<'ctx>,
        spec: &SegSpec,
        start: u64,
        bits: u64,
    ) -> CgResult<Option<IntValue<'ctx>>> {
        let whole = start.is_multiple_of(8) && bits.is_multiple_of(8);
        if bits == 0 || bits > MAX_RUN_BITS || spec.signed || (bits > 8 && (spec.little || whole)) {
            return Ok(None);
        }
        let base = self.bin_base_addr(f, subject)?;
        let base = self
            .builder
            .build_int_to_ptr(base, self.ptrt, "bb.p")
            .map_err(be)?;
        let first = start / 8;
        let last = (start + bits - 1) / 8;
        let mut acc = self.i64t.const_zero();
        for index in first..=last {
            let byte = self.load_byte(base, index)?;
            let high = self
                .builder
                .build_left_shift(acc, self.i64t.const_int(8, false), "bb.sh")
                .map_err(be)?;
            acc = self.builder.build_or(high, byte, "bb.acc").map_err(be)?;
        }
        let shift = 8 * (last + 1) - start - bits;
        let down = self
            .builder
            .build_right_shift(acc, self.i64t.const_int(shift, false), false, "bb.dn")
            .map_err(be)?;
        let v = self
            .builder
            .build_and(down, self.i64t.const_int((1 << bits) - 1, false), "bb.msk")
            .map_err(be)?;
        self.retag_int(v).map(Some)
    }

    /// Goes to `fail` if the bytes at `off`, at the start of a byte, are not `bytes`.
    fn match_literal_bytes(
        &self,
        f: FunctionValue<'ctx>,
        subject: IntValue<'ctx>,
        (static_off, off): (Option<u64>, IntValue<'ctx>),
        bytes: &[u8],
        fail: BasicBlock<'ctx>,
    ) -> CgResult<()> {
        let ok = match static_off {
            Some(start) if bytes.len() <= 16 => {
                let base = self.bin_base_addr(f, subject)?;
                let base = self
                    .builder
                    .build_int_to_ptr(base, self.ptrt, "bm.p")
                    .map_err(be)?;
                let mut ok = self.ctx.bool_type().const_all_ones();
                for (index, byte) in (start / 8..).zip(bytes) {
                    let got = self.load_byte(base, index)?;
                    let want = self.i64t.const_int(*byte as u64, false);
                    let eq = self
                        .builder
                        .build_int_compare(IntPredicate::EQ, got, want, "bm.eq")
                        .map_err(be)?;
                    ok = self.builder.build_and(ok, eq, "bm.and").map_err(be)?;
                }
                ok
            }
            _ => {
                let ptr = self
                    .builder
                    .build_ptr_to_int(self.static_bytes(bytes)?, self.i64t, "bmb.p")
                    .map_err(be)?;
                let len = self.i64t.const_int(bytes.len() as u64, false);
                let ok = self.call_leaf("mana_rt_bin_match_bytes", &[subject, off, ptr, len])?;
                self.builder
                    .build_int_compare(IntPredicate::NE, ok, self.i64t.const_zero(), "bmb.ok")
                    .map_err(be)?
            }
        };
        self.branch_test(f, ok, fail)
    }

    fn seg_bits(
        &self,
        f: FunctionValue<'ctx>,
        size: &SegSize,
        scope: &mut Scope<'ctx>,
        fail: BasicBlock<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        match size {
            SegSize::Bits(bits) => Ok(self.i64t.const_int(*bits, false)),
            SegSize::All { .. } => Err("internal: seg_bits on rest segment".into()),
            SegSize::Dyn { size, unit } => {
                let v = self.compile_value(f, size, scope)?;
                self.dyn_seg_bits(f, v, *unit, fail)
            }
        }
    }

    /// The bits of a segment of `size` units. A size that is not valid goes to
    /// `fail`.
    fn dyn_seg_bits(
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
        // Unsigned, so that it also excludes a negative size.
        let most = self.i64t.const_int((1 << 60) / unit.max(1), false);
        let in_range = self
            .builder
            .build_int_compare(IntPredicate::ULE, raw, most, "sz.range")
            .map_err(be)?;
        check(in_range)?;
        self.builder
            .build_int_mul(raw, self.i64t.const_int(unit, false), "sz.bits")
            .map_err(be)
    }

    /// Goes to `fail` if the rest of `left` bits is not a multiple of `unit`.
    fn check_rest(
        &self,
        f: FunctionValue<'ctx>,
        left: IntValue<'ctx>,
        phase: BitPhase,
        unit: u64,
        fail: BasicBlock<'ctx>,
    ) -> CgResult<()> {
        if unit % 8 != 0 && !matches!(phase.0, None | Some(0)) {
            return Err("TODO(bitstring): byte segment at a sub-byte offset".into());
        }
        let over = self
            .builder
            .build_int_unsigned_rem(left, self.i64t.const_int(unit.max(1), false), "rest.over")
            .map_err(be)?;
        let ok = self
            .builder
            .build_int_compare(IntPredicate::EQ, over, self.i64t.const_zero(), "rest.ok")
            .map_err(be)?;
        self.branch_test(f, ok, fail)?;
        if unit % 8 != 0 && phase != BitPhase::START {
            self.check_whole(f, left)?;
        }
        Ok(())
    }

    /// Raises an error for a part of a binary that BEAM represents, and this
    /// runtime does not.
    fn check_whole(&self, f: FunctionValue<'ctx>, bits: IntValue<'ctx>) -> CgResult<()> {
        let low = self
            .builder
            .build_and(bits, self.i64t.const_int(7, false), "sz.low")
            .map_err(be)?;
        let whole = self
            .builder
            .build_int_compare(IntPredicate::EQ, low, self.i64t.const_zero(), "sz.whole")
            .map_err(be)?;
        let unaligned = self.ctx.append_basic_block(f, "sz.unaligned");
        self.branch_test(f, whole, unaligned)?;
        let cont = self.builder.get_insert_block().unwrap();
        self.builder.position_at_end(unaligned);
        // TODO(bitstring)
        self.emit_call_abort(f, "a binary segment that is not a whole number of bytes")?;
        self.builder.build_unreachable().map_err(be)?;
        self.builder.position_at_end(cont);
        Ok(())
    }

    /// Goes to `fail` if the runtime returned the sentinel instead of a term.
    fn branch_value(
        &self,
        f: FunctionValue<'ctx>,
        v: IntValue<'ctx>,
        fail: BasicBlock<'ctx>,
    ) -> CgResult<()> {
        let ok = self
            .builder
            .build_int_compare(IntPredicate::NE, v, self.sentinel(), "seg.ok")
            .map_err(be)?;
        self.branch_test(f, ok, fail)
    }

    fn branch_not_negative(
        &self,
        f: FunctionValue<'ctx>,
        v: IntValue<'ctx>,
        fail: BasicBlock<'ctx>,
    ) -> CgResult<()> {
        let ok = self
            .builder
            .build_int_compare(IntPredicate::SGE, v, self.i64t.const_zero(), "seg.nn")
            .map_err(be)?;
        self.branch_test(f, ok, fail)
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
