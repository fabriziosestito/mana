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

pub(crate) fn coalesce_bit_runs(
    segs: &[mana_syntax::BinSegment<Box<Expr>>],
    specs: &[SegSpec],
) -> CgResult<Vec<mana_syntax::BinSegment<Box<Expr>>>> {
    let mask = |v: &Expr, bits: u64| -> Expr {
        Expr::Call {
            module: "erlang".to_string(),
            name: "band".to_string(),
            args: vec![v.clone(), Expr::Lit(Literal::Int((1i64 << bits) - 1))],
        }
    };
    let mut out: Vec<mana_syntax::BinSegment<Box<Expr>>> = Vec::with_capacity(segs.len());
    let mut run: Vec<(&Expr, u64)> = Vec::new();
    let flush = |run: &mut Vec<(&Expr, u64)>,
                 out: &mut Vec<mana_syntax::BinSegment<Box<Expr>>>|
     -> CgResult<()> {
        if run.is_empty() {
            return Ok(());
        }
        let total: u64 = run.iter().map(|(_, b)| b).sum();
        if !total.is_multiple_of(8) {
            return Err(format!(
                "TODO(bitstring): sub-byte segments do not group to a whole byte ({} bits)",
                total
            ));
        }
        if total > 57 {
            return Err(format!(
                "TODO(bitstring): coalesced bit run exceeds small-int width ({} bits)",
                total
            ));
        }
        let mut it = run.drain(..);
        let (v0, b0) = it.next().unwrap();
        let mut acc = mask(v0, b0);
        for (v, b) in it {
            let shifted = Expr::Call {
                module: "erlang".to_string(),
                name: "bsl".to_string(),
                args: vec![acc, Expr::Lit(Literal::Int(b as i64))],
            };
            acc = Expr::Call {
                module: "erlang".to_string(),
                name: "bor".to_string(),
                args: vec![shifted, mask(v, b)],
            };
        }
        out.push(mana_syntax::BinSegment {
            value: Box::new(acc),
            spec: mana_syntax::BinSpec {
                size: Expr::Lit(Literal::Int((total / 8) as i64)),
                unit: Expr::Lit(Literal::Int(8)),
                ty: Expr::Lit(Literal::Atom("integer".to_string())),
                flags: Expr::Lit(Literal::Nil),
            },
        });
        Ok(())
    };
    for (seg, spec) in segs.iter().zip(specs) {
        match &spec.kind {
            SegKind::Int {
                size: SegSize::Bits(b),
            } => run.push((seg.value.as_ref(), *b)),
            _ => {
                flush(&mut run, &mut out)?;
                out.push(seg.clone());
            }
        }
    }
    flush(&mut run, &mut out)?;
    Ok(out)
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
        Expr::Lit(Literal::Int(u)) => *u,
        // A utf8/utf16/utf32 segment carries 'undefined' as its size and unit.
        _ if ty.starts_with("utf") => 0,
        _ => return Err("bitstring segment unit is not a constant".into()),
    };
    let mut flags = Vec::new();
    atom_list(&spec.flags, &mut flags);
    let little = flags.iter().any(|f| f == "little" || f == "native");
    let signed = flags.iter().any(|f| f == "signed");
    let const_bytes_of = |sz: i64| -> Result<u64, String> {
        let bits = sz * unit;
        if bits % 8 != 0 || bits < 0 {
            return Err(format!(
                "TODO(bitstring): only byte-aligned segments are supported (got {} bits)",
                bits
            ));
        }
        Ok((bits / 8) as u64)
    };
    let utf = |width| SegKind::Utf { width };
    let kind = match (ty, &spec.size) {
        ("utf8", _) => utf(UtfWidth::Utf8),
        ("utf16", _) => utf(UtfWidth::Utf16),
        ("utf32", _) => utf(UtfWidth::Utf32),
        ("integer", Expr::Lit(Literal::Int(sz))) => {
            let bits = sz * unit;
            if bits >= 0 && bits % 8 != 0 && bits <= 57 && !little && !signed {
                SegKind::Int {
                    size: SegSize::Bits(bits as u64),
                }
            } else {
                SegKind::Int {
                    size: SegSize::Bytes(const_bytes_of(*sz)?),
                }
            }
        }
        ("binary", Expr::Lit(Literal::Atom(a))) if a == "all" => {
            SegKind::Bin { size: SegSize::All }
        }
        ("binary", Expr::Lit(Literal::Int(sz))) => SegKind::Bin {
            size: SegSize::Bytes(const_bytes_of(*sz)?),
        },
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
        ("float", Expr::Lit(Literal::Int(sz)))
            if matches!(sz.checked_mul(unit), Some(16 | 32 | 64)) =>
        {
            SegKind::Float {
                size: SegSize::Bytes((sz * unit / 8) as u64),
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
                size: SegSize::Bytes(n),
            } => {
                matches!(
                    seg_const_bytes(s.value.as_ref(), n, spec.little),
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
        if specs.iter().any(|s| {
            matches!(
                s.kind,
                SegKind::Int {
                    size: SegSize::Bits(_)
                }
            )
        }) {
            let rewritten = coalesce_bit_runs(segs, &specs)?;
            return self.compile_binary_construct(f, &rewritten, scope);
        }
        let mut const_bytes: Vec<Option<Vec<u8>>> = Vec::with_capacity(specs.len());
        for (spec, seg) in specs.iter().zip(segs) {
            const_bytes.push(match &spec.kind {
                SegKind::Utf { width } => utf_const_bytes(seg.value.as_ref(), *width, spec.little),
                SegKind::Int {
                    size: SegSize::Bytes(n),
                } => seg_const_bytes(seg.value.as_ref(), *n, spec.little)?,
                SegKind::Int {
                    size: SegSize::Bits(_),
                } => return Err("TODO(bitstring): sub-byte segments in construction".into()),
                SegKind::Int {
                    size: SegSize::Dyn { .. },
                } => None,
                SegKind::Int { size: SegSize::All } => {
                    return Err("bitstring: integer segment with size 'all'".into())
                }
                SegKind::Bin { .. } | SegKind::Float { .. } => None,
            });
        }
        if const_bytes.iter().all(|c| c.is_some()) {
            let all: Vec<u8> = const_bytes
                .iter()
                .flat_map(|c| c.as_ref().unwrap().iter().copied())
                .collect();
            return self.static_binary(&all);
        }
        let nil_expr = Expr::Lit(Literal::Nil);
        let mut children: Vec<&Expr> = Vec::new();
        for ((spec, seg), cb) in specs.iter().zip(segs).zip(&const_bytes) {
            children.push(if cb.is_some() {
                &nil_expr
            } else {
                seg.value.as_ref()
            });
            match &spec.kind {
                SegKind::Int {
                    size: SegSize::Dyn { size, .. },
                }
                | SegKind::Bin {
                    size: SegSize::Dyn { size, .. },
                }
                | SegKind::Float {
                    size: SegSize::Dyn { size, .. },
                } if cb.is_none() => children.push(size),
                _ => children.push(&nil_expr),
            }
        }
        let rooted = self.eval_all_rooted(f, &children, scope)?;
        let value_of = |i: usize| &rooted[2 * i];
        let mut const_total: u64 = 0;
        for (i, spec) in specs.iter().enumerate() {
            match (&const_bytes[i], &spec.kind) {
                (Some(bytes), _) => const_total += bytes.len() as u64,
                (
                    None,
                    SegKind::Int {
                        size: SegSize::Bytes(n),
                    }
                    | SegKind::Bin {
                        size: SegSize::Bytes(n),
                    }
                    | SegKind::Float {
                        size: SegSize::Bytes(n),
                    },
                ) => const_total += n,
                _ => {}
            }
        }
        let mut total = self.i64t.const_int(const_total, false);
        let mut dyn_sizes: Vec<Option<IntValue<'ctx>>> = vec![None; specs.len()];
        for (i, spec) in specs.iter().enumerate() {
            if const_bytes[i].is_some() {
                continue;
            }
            let add = match &spec.kind {
                SegKind::Bin { size: SegSize::All } => {
                    let v = self.rooted_get(value_of(i))?;
                    let call = self
                        .builder
                        .build_call(
                            self.rt_pt_i64("mana_rt_byte_size"),
                            &[self.ctx_val().into(), v.into()],
                            "bsz",
                        )
                        .map_err(be)?;
                    let szt = call_result(call)?.into_int_value();
                    let szt = self.check_exc(f, szt)?;
                    Some(
                        self.builder
                            .build_right_shift(szt, self.i64t.const_int(3, false), true, "bsz.raw")
                            .map_err(be)?,
                    )
                }
                SegKind::Bin {
                    size: SegSize::Dyn { unit, .. },
                }
                | SegKind::Int {
                    size: SegSize::Dyn { unit, .. },
                } => {
                    let size = self.rooted_get(&rooted[2 * i + 1])?;
                    let source = match &spec.kind {
                        SegKind::Bin { .. } => self.rooted_get(value_of(i))?,
                        _ => self.i64t.const_zero(),
                    };
                    let unit = self.i64t.const_int(*unit as u64, false);
                    let bytes =
                        self.call_runtime(f, "mana_rt_segment_bytes", &[size, unit, source])?;
                    Some(self.untag_int(bytes)?)
                }
                SegKind::Float {
                    size: SegSize::Dyn { unit, .. },
                } => {
                    let size = self.rooted_get(&rooted[2 * i + 1])?;
                    let unit = self.i64t.const_int(*unit as u64, false);
                    let bytes =
                        self.call_runtime(f, "mana_rt_float_segment_bytes", &[size, unit])?;
                    Some(self.untag_int(bytes)?)
                }
                SegKind::Utf { width } => {
                    let v = self.rooted_get(value_of(i))?;
                    let width = self.i64t.const_int(*width as u64, false);
                    let call = self
                        .builder
                        .build_call(
                            self.rt_tt_i64("mana_rt_utf_bytes"),
                            &[v.into(), width.into()],
                            "utfw",
                        )
                        .map_err(be)?;
                    let w = call_result(call)?.into_int_value();
                    let ok = self
                        .builder
                        .build_int_compare(IntPredicate::NE, w, self.i64t.const_zero(), "utfw.ok")
                        .map_err(be)?;
                    self.guard_badarg(f, ok)?;
                    Some(w)
                }
                _ => None,
            };
            if let Some(a) = add {
                dyn_sizes[i] = Some(a);
                total = self.builder.build_int_add(total, a, "btot").map_err(be)?;
            }
        }
        // The runtime copies the first segment.
        let appends = !self.reason_alloc.get()
            && specs.len() > 1
            && matches!(specs[0].kind, SegKind::Bin { size: SegSize::All })
            && const_bytes[0].is_none();
        let alloc_name = if self.reason_alloc.get() {
            "mana_rt_bin_alloc_reason"
        } else {
            "mana_rt_bin_alloc"
        };
        let alloc_fn = self.rt_fn(alloc_name, || {
            self.i64t.fn_type(
                &[
                    BasicMetadataTypeEnum::PointerType(self.ptrt),
                    BasicMetadataTypeEnum::IntType(self.i64t),
                ],
                false,
            )
        });
        let bin = if appends {
            let first = self.rooted_get(value_of(0))?;
            let call = self
                .builder
                .build_call(
                    self.rt_fn("mana_rt_bin_append", || self.c_fn_type(2)),
                    &[self.ctx_val().into(), first.into(), total.into()],
                    "bin",
                )
                .map_err(be)?;
            call_result(call)?.into_int_value()
        } else {
            let call = self
                .builder
                .build_call(alloc_fn, &[self.ctx_val().into(), total.into()], "bin")
                .map_err(be)?;
            call_result(call)?.into_int_value()
        };
        let mut off = self.i64t.const_zero();
        let mut i = 0usize;
        if appends {
            off = dyn_sizes[0].unwrap();
            i = 1;
        }
        while i < specs.len() {
            let spec = &specs[i];
            if const_bytes[i].is_some() {
                let mut run: Vec<u8> = Vec::new();
                while i < specs.len() {
                    match &const_bytes[i] {
                        Some(bytes) => {
                            run.extend_from_slice(bytes);
                            i += 1;
                        }
                        None => break,
                    }
                }
                let ptr = self.static_bytes(&run)?;
                self.builder
                    .build_call(
                        self.rt_fn("mana_rt_bin_write_bytes", || {
                            self.ctx.void_type().fn_type(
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
                            bin.into(),
                            off.into(),
                            ptr.into(),
                            self.i64t.const_int(run.len() as u64, false).into(),
                        ],
                        "",
                    )
                    .map_err(be)?;
                off = self
                    .builder
                    .build_int_add(off, self.i64t.const_int(run.len() as u64, false), "boff")
                    .map_err(be)?;
                continue;
            }
            let v = self.rooted_get(value_of(i))?;
            match &spec.kind {
                SegKind::Int { size } => {
                    let nbytes = match size {
                        SegSize::Bytes(n) => self.i64t.const_int(*n, false),
                        _ => dyn_sizes[i].unwrap(),
                    };
                    let call = self
                        .builder
                        .build_call(
                            self.rt_fn("mana_rt_bin_write_int", || {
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
                            }),
                            &[
                                self.ctx_val().into(),
                                bin.into(),
                                off.into(),
                                v.into(),
                                nbytes.into(),
                                self.i64t.const_int(spec.little as u64, false).into(),
                            ],
                            "bwi",
                        )
                        .map_err(be)?;
                    let r = call_result(call)?.into_int_value();
                    self.check_exc(f, r)?;
                    off = self
                        .builder
                        .build_int_add(off, nbytes, "boff")
                        .map_err(be)?;
                }
                SegKind::Bin { size } => {
                    let (adv, len_arg) = match size {
                        SegSize::All => (
                            dyn_sizes[i].unwrap(),
                            self.i64t.const_int(WHOLE_BINARY, false),
                        ),
                        SegSize::Bits(_) => {
                            return Err("TODO(bitstring): sub-byte binary segment".into())
                        }
                        SegSize::Bytes(n) => {
                            let c = self.i64t.const_int(*n, false);
                            (c, c)
                        }
                        SegSize::Dyn { .. } => {
                            let d = dyn_sizes[i].unwrap();
                            (d, d)
                        }
                    };
                    let call = self
                        .builder
                        .build_call(
                            self.rt_fn("mana_rt_bin_write_bin", || {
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
                                bin.into(),
                                off.into(),
                                v.into(),
                                len_arg.into(),
                            ],
                            "bwb",
                        )
                        .map_err(be)?;
                    let r = call_result(call)?.into_int_value();
                    self.check_exc(f, r)?;
                    off = self.builder.build_int_add(off, adv, "boff").map_err(be)?;
                }
                SegKind::Float { size } => {
                    let nbytes = match size {
                        SegSize::Bytes(n) => self.i64t.const_int(*n, false),
                        _ => dyn_sizes[i].unwrap(),
                    };
                    let little = self.i64t.const_int(spec.little as u64, false);
                    let args = [bin, off, v, nbytes, little];
                    self.call_runtime(f, "mana_rt_bin_write_float", &args)?;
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
                            self.rt_fn("mana_rt_bin_write_utf", || {
                                self.i64t
                                    .fn_type(&[BasicMetadataTypeEnum::IntType(self.i64t); 5], false)
                            }),
                            &[
                                bin.into(),
                                off.into(),
                                v.into(),
                                width.into(),
                                little.into(),
                            ],
                            "bwu",
                        )
                        .map_err(be)?;
                    let w = call_result(call)?.into_int_value();
                    off = self.builder.build_int_add(off, w, "boff").map_err(be)?;
                }
            }
            i += 1;
        }
        Ok(bin)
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
