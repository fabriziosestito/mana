use crate::*;

pub(crate) fn atom_list(e: &Expr, out: &mut Vec<String>) {
    match e {
        Expr::Lit(Literal::Atom(a)) => out.push(a.clone()),
        Expr::Cons(h, t) => {
            atom_list(h, out);
            atom_list(t, out);
        }
        _ => {}
    }
}

/// The most bits of a run that compiled code gathers in a register.
pub(crate) const MAX_RUN_BITS: u64 = 57;

/// The end of the run of integers that starts at `start`, at the start of a byte,
/// and ends at the end of one. None if the first integer is a whole number of
/// bytes, or if the run does not fit in a register.
fn bit_run(specs: &[SegSpec], start: usize) -> Option<usize> {
    let mut total = 0;
    for (i, spec) in specs.iter().enumerate().skip(start) {
        let SegKind::Int {
            size: SegSize::Bits(bits),
        } = spec.kind
        else {
            return None;
        };
        total += bits;
        if total > MAX_RUN_BITS || (spec.little && bits > 8) {
            return None;
        }
        if total.is_multiple_of(8) {
            return (i > start).then_some(i + 1);
        }
    }
    None
}

pub(crate) fn parse_seg_spec(spec: &mana_syntax::BinSpec) -> Result<SegSpec, String> {
    let ty = match &spec.ty {
        Expr::Lit(Literal::Atom(a)) => a.as_str(),
        other => {
            return Err(format!(
                "bitstring segment type is not an atom: {:?}",
                other
            ))
        }
    };
    let unit = match &spec.unit {
        Expr::Lit(Literal::Int(u)) => u64::try_from(*u).map_err(|_| "negative segment unit")?,
        // A utf8/utf16/utf32 segment carries 'undefined' as its size and unit.
        _ if ty.starts_with("utf") => 0,
        _ => return Err("bitstring segment unit is not a constant".into()),
    };
    let mut flags = Vec::new();
    atom_list(&spec.flags, &mut flags);
    let little = flags.iter().any(|f| f == "little" || f == "native");
    let signed = flags.iter().any(|f| f == "signed");
    let const_bits = |size: i64| -> Result<u64, String> {
        let bits = u64::try_from(size).ok().and_then(|s| s.checked_mul(unit));
        bits.filter(|&bits| bits < 1 << 58)
            .ok_or_else(|| format!("a binary segment with the size {size}"))
    };
    let utf = |width| SegKind::Utf { width };
    let kind = match (ty, &spec.size) {
        ("utf8", _) => utf(UtfWidth::Utf8),
        ("utf16", _) => utf(UtfWidth::Utf16),
        ("utf32", _) => utf(UtfWidth::Utf32),
        ("integer", Expr::Lit(Literal::Int(sz))) => SegKind::Int {
            size: SegSize::Bits(const_bits(*sz)?),
        },
        ("binary", Expr::Lit(Literal::Atom(a))) if a == "all" => SegKind::Bin {
            size: SegSize::All { unit },
        },
        ("binary", Expr::Lit(Literal::Int(sz))) => {
            let bits = const_bits(*sz)?;
            if !bits.is_multiple_of(8) {
                return Err(format!(
                    "TODO(bitstring): only byte-aligned segments are supported (got {bits} bits)"
                ));
            }
            SegKind::Bin {
                size: SegSize::Bits(bits),
            }
        }
        ("integer", e) => SegKind::Int {
            size: SegSize::Dyn {
                size: e.clone(),
                unit,
            },
        },
        ("binary", e) => SegKind::Bin {
            size: SegSize::Dyn {
                size: e.clone(),
                unit,
            },
        },
        ("float", Expr::Lit(Literal::Int(sz))) if matches!(const_bits(*sz), Ok(16 | 32 | 64)) => {
            SegKind::Float {
                size: SegSize::Bits(const_bits(*sz)?),
            }
        }
        ("float", e) => SegKind::Float {
            size: SegSize::Dyn {
                size: e.clone(),
                unit,
            },
        },
        (other, _) => return Err(format!("unsupported bitstring segment type '{}'", other)),
    };
    Ok(SegSpec {
        little,
        signed,
        kind,
    })
}

pub(crate) fn big_to_bytes(dec: &str, nbytes: usize, little: bool) -> Result<Vec<u8>, String> {
    let (negative, magnitude) = match dec.strip_prefix('-') {
        Some(rest) => (true, rest),
        None => (false, dec),
    };
    let mut digits: Vec<u8> = Vec::with_capacity(dec.len());
    for c in magnitude.bytes() {
        if !c.is_ascii_digit() {
            return Err(format!("bad big-integer literal '{}'", dec));
        }
        digits.push(c - b'0');
    }
    let mut le = Vec::new();
    while digits.iter().any(|&d| d != 0) {
        let mut rem: u32 = 0;
        let mut q = Vec::with_capacity(digits.len());
        for &d in &digits {
            let cur = rem * 10 + d as u32;
            q.push((cur / 256) as u8);
            rem = cur % 256;
        }
        le.push(rem as u8);
        while q.first() == Some(&0) {
            q.remove(0);
        }
        digits = q;
    }
    le.resize(nbytes, 0);
    le.truncate(nbytes);
    if negative {
        let mut carry = true;
        for b in &mut le {
            (*b, carry) = (!*b).overflowing_add(carry as u8);
        }
    }
    if !little {
        le.reverse();
    }
    Ok(le)
}

pub(crate) fn seg_const_bytes(
    value: &Expr,
    nbytes: u64,
    little: bool,
) -> Result<Option<Vec<u8>>, String> {
    match value {
        Expr::Lit(Literal::Int(n)) => {
            let mut out = Vec::with_capacity(nbytes as usize);
            let v = *n as u64;
            for i in 0..nbytes {
                let shift = 8 * if little { i } else { nbytes - 1 - i };
                out.push(if shift < 64 {
                    (v >> shift) as u8
                } else {
                    if *n < 0 {
                        0xff
                    } else {
                        0
                    }
                });
            }
            Ok(Some(out))
        }
        Expr::Lit(Literal::Big(d)) => Ok(Some(big_to_bytes(d, nbytes as usize, little)?)),
        _ => Ok(None),
    }
}

/// The bytes of a literal code point. `None` for a term that raises `badarg`.
fn utf_const_bytes(value: &Expr, width: UtfWidth, little: bool) -> Option<Vec<u8>> {
    let Expr::Lit(Literal::Int(cp)) = value else {
        return None;
    };
    let c = char::from_u32(u32::try_from(*cp).ok()?)?;
    let unit_bytes = |unit: &u16| match little {
        true => unit.to_le_bytes(),
        false => unit.to_be_bytes(),
    };
    Some(match width {
        UtfWidth::Utf8 => c.encode_utf8(&mut [0; 4]).as_bytes().to_vec(),
        UtfWidth::Utf16 => c
            .encode_utf16(&mut [0; 2])
            .iter()
            .flat_map(unit_bytes)
            .collect(),
        UtfWidth::Utf32 if little => (c as u32).to_le_bytes().to_vec(),
        UtfWidth::Utf32 => (c as u32).to_be_bytes().to_vec(),
    })
}

pub(crate) fn binary_all_const(segs: &[mana_syntax::BinSegment<Box<Expr>>]) -> bool {
    segs.iter().all(|s| match parse_seg_spec(&s.spec) {
        Ok(spec) => match spec.kind {
            SegKind::Utf { width } => {
                utf_const_bytes(s.value.as_ref(), width, spec.little).is_some()
            }
            SegKind::Int {
                size: SegSize::Bits(bits),
            } if bits.is_multiple_of(8) => {
                matches!(
                    seg_const_bytes(s.value.as_ref(), bits / 8, spec.little),
                    Ok(Some(_))
                )
            }
            _ => false,
        },
        Err(_) => false,
    })
}

impl<'ctx, 'p> Cg<'ctx, 'p> {
    pub(crate) fn build_list_from_rooted(
        &self,
        rooted: &[Rooted<'ctx>],
    ) -> CgResult<IntValue<'ctx>> {
        if rooted.is_empty() {
            return Ok(self.nil());
        }
        if self.reason_alloc.get() {
            let mut tail = self.nil();
            for r in rooted.iter().rev() {
                let p = self.alloc_words_kind(2, true)?;
                let v = self.rooted_get(r)?;
                self.store_word(p, 0, v)?;
                self.store_word(p, 1, tail)?;
                let addr = self
                    .builder
                    .build_ptr_to_int(p, self.i64t, "cons.addr")
                    .map_err(be)?;
                tail = self
                    .builder
                    .build_or(addr, self.i64t.const_int(TAG_CONS, false), "cons")
                    .map_err(be)?;
            }
            return Ok(tail);
        }
        let n = rooted.len() as u64;
        let p = self.alloc_words_kind(2 * n, true)?;
        let base = self
            .builder
            .build_ptr_to_int(p, self.i64t, "list.base")
            .map_err(be)?;
        let mut head = self.nil();
        for (i, r) in rooted.iter().enumerate().rev() {
            let v = self.rooted_get(r)?;
            self.store_word(p, 2 * i as u64, v)?;
            self.store_word(p, 2 * i as u64 + 1, head)?;
            let addr = self
                .builder
                .build_int_add(base, self.i64t.const_int(16 * i as u64, false), "cell.addr")
                .map_err(be)?;
            head = self
                .builder
                .build_or(addr, self.i64t.const_int(TAG_CONS, false), "cons")
                .map_err(be)?;
        }
        Ok(head)
    }

    /// Calls a runtime function that takes no context and does not raise.
    pub(crate) fn call_leaf(
        &self,
        symbol: &str,
        argv: &[IntValue<'ctx>],
    ) -> CgResult<IntValue<'ctx>> {
        let callee = self.rt_fn(symbol, || {
            let params = vec![BasicMetadataTypeEnum::IntType(self.i64t); argv.len()];
            self.i64t.fn_type(&params, false)
        });
        let args: Vec<BasicMetadataValueEnum> = argv.iter().map(|&a| a.into()).collect();
        let call = self.builder.build_call(callee, &args, "leaf").map_err(be)?;
        Ok(call_result(call)?.into_int_value())
    }

    /// All sizes and offsets here are in bits, except those of the allocation.
    pub(crate) fn compile_binary_construct(
        &self,
        f: FunctionValue<'ctx>,
        segs: &[mana_syntax::BinSegment<Box<Expr>>],
        scope: &mut Scope<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        let specs = segs
            .iter()
            .map(|s| parse_seg_spec(&s.spec))
            .collect::<Result<Vec<_>, _>>()?;
        let mut const_bytes: Vec<Option<Vec<u8>>> = Vec::with_capacity(specs.len());
        for (spec, seg) in specs.iter().zip(segs) {
            const_bytes.push(match &spec.kind {
                SegKind::Utf { width } => utf_const_bytes(seg.value.as_ref(), *width, spec.little),
                SegKind::Int {
                    size: SegSize::Bits(bits),
                } if bits.is_multiple_of(8) => {
                    seg_const_bytes(seg.value.as_ref(), bits / 8, spec.little)?
                }
                SegKind::Int {
                    size: SegSize::All { .. },
                } => return Err("bitstring: integer segment with size 'all'".into()),
                _ => None,
            });
        }
        if const_bytes.iter().all(|c| c.is_some()) {
            let all: Vec<u8> = const_bytes
                .iter()
                .flat_map(|c| c.as_ref().unwrap().iter().copied())
                .collect();
            return self.static_binary(&all);
        }
        let end = specs
            .iter()
            .fold(BitPhase::START, |phase, spec| phase.after(&spec.kind));
        if matches!(end.0, Some(phase) if phase != 0) {
            let bits: u64 = specs.iter().filter_map(|s| s.kind.const_bits()).sum();
            return Err(format!(
                "TODO(bitstring): sub-byte segments do not group to a whole byte ({bits} bits)"
            ));
        }
        let nil_expr = Expr::Lit(Literal::Nil);
        let mut children: Vec<&Expr> = Vec::new();
        for ((spec, seg), cb) in specs.iter().zip(segs).zip(&const_bytes) {
            children.push(if cb.is_some() {
                &nil_expr
            } else {
                seg.value.as_ref()
            });
            children.push(match spec.kind.dyn_size() {
                Some((size, _)) if cb.is_none() => size,
                _ => &nil_expr,
            });
        }
        let rooted = self.eval_all_rooted(f, &children, scope)?;
        let value_of = |i: usize| &rooted[2 * i];
        let int = |v: u64| self.i64t.const_int(v, false);
        let mut const_total: u64 = 0;
        for (bytes, spec) in const_bytes.iter().zip(&specs) {
            const_total += match bytes {
                Some(bytes) => 8 * bytes.len() as u64,
                None => spec.kind.const_bits().unwrap_or(0),
            };
        }
        let mut total = int(const_total);
        let mut dyn_sizes: Vec<Option<IntValue<'ctx>>> = vec![None; specs.len()];
        for (i, spec) in specs.iter().enumerate() {
            if const_bytes[i].is_some() {
                continue;
            }
            let bits = match &spec.kind {
                SegKind::Bin {
                    size: SegSize::All { .. },
                } => {
                    let v = self.rooted_get(value_of(i))?;
                    let bytes = self.call_runtime(f, "mana_rt_byte_size", &[v])?;
                    // The tag of a small integer is as wide as the 3 bits of a byte.
                    self.builder
                        .build_and(bytes, int(!TAG_MASK), "bsz.bits")
                        .map_err(be)?
                }
                SegKind::Utf { width } => {
                    let v = self.rooted_get(value_of(i))?;
                    let bits = self.call_leaf("mana_rt_utf_bits", &[v, int(*width as u64)])?;
                    let ok = self
                        .builder
                        .build_int_compare(IntPredicate::NE, bits, int(0), "utfw.ok")
                        .map_err(be)?;
                    self.guard_badarg(f, ok)?;
                    bits
                }
                kind => {
                    let Some((_, unit)) = kind.dyn_size() else {
                        continue;
                    };
                    let size = self.rooted_get(&rooted[2 * i + 1])?;
                    let bits = if let SegKind::Float { .. } = kind {
                        self.call_runtime(f, "mana_rt_float_segment_bits", &[size, int(unit)])?
                    } else {
                        let source = match kind {
                            SegKind::Bin { .. } => self.rooted_get(value_of(i))?,
                            _ => int(0),
                        };
                        let args = [size, int(unit), source];
                        self.call_runtime(f, "mana_rt_segment_bits", &args)?
                    };
                    self.untag_int(bits)?
                }
            };
            dyn_sizes[i] = Some(bits);
            total = self
                .builder
                .build_int_add(total, bits, "btot")
                .map_err(be)?;
        }
        let total = if end.0.is_none() {
            let bytes = self.call_runtime(f, "mana_rt_whole_bytes", &[total])?;
            self.untag_int(bytes)?
        } else {
            self.builder
                .build_right_shift(total, int(3), false, "btot.bytes")
                .map_err(be)?
        };
        // The runtime copies the first segment.
        let appends = !self.reason_alloc.get()
            && specs.len() > 1
            && matches!(
                specs[0].kind,
                SegKind::Bin {
                    size: SegSize::All { .. }
                }
            )
            && const_bytes[0].is_none();
        let bin = if appends {
            let first = self.rooted_get(value_of(0))?;
            self.call_ctx("mana_rt_bin_append", &[first, total])?
        } else if self.reason_alloc.get() {
            self.call_ctx("mana_rt_bin_alloc_reason", &[total])?
        } else {
            self.call_ctx("mana_rt_bin_alloc", &[total])?
        };
        let mut off = int(0);
        let mut phase = BitPhase::START;
        let mut i = 0usize;
        if appends {
            off = dyn_sizes[0].unwrap();
            i = 1;
        }
        while i < specs.len() {
            let advance = |by| self.builder.build_int_add(off, by, "boff").map_err(be);
            let start = i;
            if const_bytes[i].is_some() {
                let mut run: Vec<u8> = Vec::new();
                while let Some(Some(bytes)) = const_bytes.get(i) {
                    run.extend_from_slice(bytes);
                    i += 1;
                }
                let len = run.len() as u64;
                let ptr = self.static_bytes(&run)?;
                let ptr = self
                    .builder
                    .build_ptr_to_int(ptr, self.i64t, "bwc.p")
                    .map_err(be)?;
                self.call_leaf("mana_rt_bin_write_bytes", &[bin, off, ptr, int(len)])?;
                off = advance(int(8 * len))?;
                // Whole bytes do not change the phase.
                continue;
            }
            if let Some(end) = (phase == BitPhase::START)
                .then(|| bit_run(&specs, i))
                .flatten()
            {
                let mut word = int(0);
                let mut bits = 0;
                for (j, seg) in segs.iter().enumerate().take(end).skip(i) {
                    let width = specs[j].kind.const_bits().expect("a run of constant sizes");
                    let low = match (&const_bytes[j], seg.value.as_ref()) {
                        // In big-endian order, because the run has no other.
                        (Some(bytes), _) => {
                            int(bytes.iter().fold(0, |word, b| word << 8 | *b as u64))
                        }
                        (_, Expr::Lit(Literal::Int(n))) => int(*n as u64 & ((1 << width) - 1)),
                        _ => self.low_bits(f, self.rooted_get(value_of(j))?, width)?,
                    };
                    let high = self
                        .builder
                        .build_left_shift(word, int(width), "run.sh")
                        .map_err(be)?;
                    word = self.builder.build_or(high, low, "run").map_err(be)?;
                    bits += width;
                }
                let word = self.retag_int(word)?;
                let args = [bin, off, word, int(bits), int(0)];
                self.call_runtime(f, "mana_rt_bin_write_int", &args)?;
                off = advance(int(bits))?;
                i = end;
                continue;
            }
            let v = self.rooted_get(value_of(i))?;
            let little = int(specs[i].little as u64);
            let bits = match (dyn_sizes[i], specs[i].kind.const_bits()) {
                (Some(bits), _) => bits,
                (None, Some(bits)) => int(bits),
                (None, None) => return Err("internal: a segment without a size".into()),
            };
            match &specs[i].kind {
                SegKind::Int { .. } => {
                    let args = [bin, off, v, bits, little];
                    self.call_runtime(f, "mana_rt_bin_write_int", &args)?;
                }
                SegKind::Bin { size } => {
                    let len = match size {
                        SegSize::All { .. } => int(WHOLE_BINARY),
                        _ => bits,
                    };
                    self.call_runtime(f, "mana_rt_bin_write_bin", &[bin, off, v, len])?;
                }
                SegKind::Float { .. } => {
                    let args = [bin, off, v, bits, little];
                    self.call_runtime(f, "mana_rt_bin_write_float", &args)?;
                }
                SegKind::Utf { width } => {
                    let args = [bin, off, v, int(*width as u64), little];
                    self.call_leaf("mana_rt_bin_write_utf", &args)?;
                }
            }
            off = advance(bits)?;
            i += 1;
            for spec in &specs[start..i] {
                phase = phase.after(&spec.kind);
            }
        }
        Ok(bin)
    }

    /// The low `bits` bits of the integer `v`, not tagged. Another term raises
    /// `badarg`.
    fn low_bits(
        &self,
        f: FunctionValue<'ctx>,
        v: IntValue<'ctx>,
        bits: u64,
    ) -> CgResult<IntValue<'ctx>> {
        let mask = self.i64t.const_int((1 << bits) - 1, false);
        let small = self.i64t.const_int(TAG_SMALL, false);
        let is_small = self
            .builder
            .build_int_compare(IntPredicate::EQ, self.tag_of(v)?, small, "lb.small")
            .map_err(be)?;
        let fast_bb = self.ctx.append_basic_block(f, "lb.fast");
        let slow_bb = self.ctx.append_basic_block(f, "lb.slow");
        let done = self.ctx.append_basic_block(f, "lb.done");
        self.builder
            .build_conditional_branch(is_small, fast_bb, slow_bb)
            .map_err(be)?;
        self.builder.position_at_end(fast_bb);
        let raw = self.untag_int(v)?;
        let fast = self.builder.build_and(raw, mask, "lb").map_err(be)?;
        self.builder.build_unconditional_branch(done).map_err(be)?;
        self.builder.position_at_end(slow_bb);
        let bits = self.i64t.const_int(bits, false);
        let slow = self.call_runtime(f, "mana_rt_low_bits", &[v, bits])?;
        let slow = self.untag_int(slow)?;
        let slow_end = self.builder.get_insert_block().unwrap();
        self.builder.build_unconditional_branch(done).map_err(be)?;
        self.builder.position_at_end(done);
        let phi = self.builder.build_phi(self.i64t, "lb.v").map_err(be)?;
        phi.add_incoming(&[(&fast, fast_bb), (&slow, slow_end)]);
        Ok(phi.as_basic_value().into_int_value())
    }

    pub(crate) fn compile_binary_const_term(
        &self,
        f: FunctionValue<'ctx>,
        bytes: &[u8],
        _scope: &mut Scope<'ctx>,
    ) -> CgResult<IntValue<'ctx>> {
        let _ = f;
        self.static_binary(bytes)
    }
}
