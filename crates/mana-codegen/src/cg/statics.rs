use crate::*;

/// A Mach-O section name must carry its segment. The runtime reads the bounds
/// of these sections through `section$start$__DATA$<name>`.
fn table_section(name: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("__DATA,{name}")
    } else {
        name.to_string()
    }
}

impl<'ctx, 'p> Cg<'ctx, 'p> {
    pub(crate) fn small_int(&self, n: i64) -> IntValue<'ctx> {
        debug_assert!((-(1i64 << 60)..(1i64 << 60)).contains(&n));
        self.i64t.const_int(((n as u64) << 3) | TAG_SMALL, false)
    }

    pub(crate) fn nil(&self) -> IntValue<'ctx> {
        self.i64t.const_int(NIL, false)
    }

    pub(crate) fn atom_global(&self, name: &str) -> GlobalValue<'ctx> {
        let mut atoms = self.atoms.borrow_mut();
        match atoms.get(name) {
            Some(g) => *g,
            None => {
                let bytes = name.as_bytes();
                let data = self.ctx.const_string(bytes, false);
                let len = self.i64t.const_int(bytes.len() as u64, false);
                let init = self.ctx.const_struct(&[len.into(), data.into()], false);
                let g = self.module.add_global(
                    init.get_type(),
                    None,
                    &format!("mana_atom.{}", sanitize(name)),
                );
                g.set_initializer(&init);
                g.set_constant(true);
                g.set_alignment(8);
                g.set_linkage(Linkage::LinkOnceODR);
                atoms.insert(name.to_string(), g);
                g
            }
        }
    }

    pub(crate) fn atom_term(&self, name: &str) -> CgResult<IntValue<'ctx>> {
        let global = self.atom_global(name);
        let as_int = self
            .builder
            .build_ptr_to_int(global.as_pointer_value(), self.i64t, "atom.addr")
            .map_err(be)?;
        self.builder
            .build_or(as_int, self.i64t.const_int(TAG_ATOM, false), "atom")
            .map_err(be)
    }

    pub(crate) fn static_binary(&self, bytes: &[u8]) -> CgResult<IntValue<'ctx>> {
        let sym = format!("mana_bin.{}", &blake3::hash(bytes).to_hex().as_str()[..16]);
        let g = match self.module.get_global(&sym) {
            Some(g) => g,
            None => {
                let header = self
                    .i64t
                    .const_int(((bytes.len() as u64) << 8) | KIND_BIN, false);
                let data = self.ctx.const_string(bytes, false);
                let init = self.ctx.const_struct(&[header.into(), data.into()], false);
                let g = self.module.add_global(init.get_type(), None, &sym);
                g.set_initializer(&init);
                g.set_constant(true);
                g.set_alignment(8);
                g.set_linkage(Linkage::LinkOnceODR);
                g
            }
        };
        self.builder
            .build_ptr_to_int(g.as_pointer_value(), self.i64t, "bin.static")
            .map_err(be)
    }

    pub(crate) fn const_term(
        &self,
        f: FunctionValue<'ctx>,
        e: &Expr,
    ) -> CgResult<Option<IntValue<'ctx>>> {
        Ok(Some(match e {
            Expr::Lit(Literal::Int(n)) => self.small_int(*n),
            Expr::Lit(Literal::Nil) => self.nil(),
            Expr::Lit(Literal::Atom(a)) => {
                let g = self.atom_global(a);
                g.as_pointer_value()
                    .const_to_int(self.i64t)
                    .const_add(self.i64t.const_int(TAG_ATOM, false))
            }
            Expr::Lit(Literal::Float(x)) => {
                let header = self.i64t.const_int((1 << 8) | KIND_FLOAT, false);
                let bits = self.i64t.const_int(x.to_bits(), false);
                self.const_boxed("mana_flt", &[header, bits], 0)
            }
            Expr::Binary(segs) if binary_all_const(segs) => {
                let mut scope = Scope::default();
                self.compile_binary_construct(f, segs, &mut scope)?
            }
            Expr::Tuple(items) => {
                let mut words = vec![self
                    .i64t
                    .const_int(((items.len() as u64) << 8) | KIND_TUPLE, false)];
                for it in items {
                    match self.const_term(f, it)? {
                        Some(v) => words.push(v),
                        None => return Ok(None),
                    }
                }
                self.const_boxed("mana_tup", &words, 0)
            }
            Expr::Cons(h, t) => {
                let (Some(hv), Some(tv)) = (self.const_term(f, h)?, self.const_term(f, t)?) else {
                    return Ok(None);
                };
                self.const_boxed("mana_cons", &[hv, tv], TAG_CONS)
            }
            _ => return Ok(None),
        }))
    }

    pub(crate) fn const_boxed(
        &self,
        prefix: &str,
        words: &[IntValue<'ctx>],
        tag: u64,
    ) -> IntValue<'ctx> {
        let key: String = words
            .iter()
            .map(|w| inkwell::values::AnyValue::print_to_string(w).to_string())
            .collect::<Vec<_>>()
            .join(",");
        let sym = format!(
            "{}.{}",
            prefix,
            &blake3::hash(key.as_bytes()).to_hex().as_str()[..16]
        );
        let g = match self.module.get_global(&sym) {
            Some(g) => g,
            None => {
                let init = self.i64t.const_array(words);
                let g = self.module.add_global(init.get_type(), None, &sym);
                g.set_initializer(&init);
                g.set_constant(true);
                g.set_alignment(8);
                g.set_linkage(Linkage::LinkOnceODR);
                g
            }
        };
        let addr = g.as_pointer_value().const_to_int(self.i64t);
        if tag == 0 {
            addr
        } else {
            addr.const_add(self.i64t.const_int(tag, false))
        }
    }

    pub(crate) fn static_bytes(&self, bytes: &[u8]) -> CgResult<PointerValue<'ctx>> {
        let data = self.ctx.const_string(bytes, false);
        let n = self.static_bytes_count.get();
        self.static_bytes_count.set(n + 1);
        let g = self
            .module
            .add_global(data.get_type(), None, &format!("mana_bytes.{}", n));
        g.set_initializer(&data);
        g.set_constant(true);
        g.set_linkage(Linkage::Internal);
        Ok(g.as_pointer_value())
    }

    /// The llvm.used list pins the globals. Without the pin, O2 can discard
    /// them, because nothing else references them.
    pub(crate) fn emit_atom_table(&self) {
        let atoms = self.atoms.borrow();
        if atoms.is_empty() {
            return;
        }
        // The entry module anchors the section, so its __start/__stop symbols
        // always exist.
        if self.is_entry_module.get() && self.behaviours.borrow().is_empty() {
            self.behaviours
                .borrow_mut()
                .push((self.module_name.clone(), self.module_name.clone()));
        }
        let behaviour_refs: Vec<PointerValue<'ctx>> = {
            let bs = self.behaviours.borrow();
            bs.iter()
                .enumerate()
                .map(|(i, (m, b))| {
                    let init = self.ctx.const_struct(
                        &[
                            atoms.get(m.as_str()).unwrap().as_pointer_value().into(),
                            atoms.get(b.as_str()).unwrap().as_pointer_value().into(),
                        ],
                        false,
                    );
                    let g = self.module.add_global(
                        init.get_type(),
                        None,
                        &format!("mana_behaviour.{}.{}", sanitize(m), i),
                    );
                    g.set_initializer(&init);
                    g.set_constant(true);
                    g.set_alignment(8);
                    g.set_section(Some(&table_section("mana_behaviours")));
                    g.set_linkage(Linkage::Internal);
                    g.as_pointer_value()
                })
                .collect()
        };
        let mut used: Vec<PointerValue<'ctx>> = Vec::with_capacity(atoms.len());
        used.extend(behaviour_refs);
        let mut export_list: Vec<(String, FunName, FunctionValue<'ctx>, FunctionValue<'ctx>)> =
            self.native_exports.borrow().clone();
        for (fname, code) in self.exports.borrow().iter() {
            let c_code = self.ccc_wrapper(*code, fname.arity);
            let fun_code = self.fun_shim(None, fname).expect("fun shim for an export");
            export_list.push((self.module_name.clone(), fname.clone(), c_code, fun_code));
        }
        for (module, fname, c_code, fun_code) in &export_list {
            let m = atoms
                .get(module.as_str())
                .expect("module atom exists")
                .as_pointer_value();
            let fa = atoms
                .get(fname.name.as_str())
                .expect("function atom exists")
                .as_pointer_value();
            let init = self.ctx.const_struct(
                &[
                    m.into(),
                    fa.into(),
                    self.i64t.const_int(fname.arity as u64, false).into(),
                    c_code.as_global_value().as_pointer_value().into(),
                    fun_code.as_global_value().as_pointer_value().into(),
                ],
                false,
            );
            let g = self.module.add_global(
                init.get_type(),
                None,
                &format!(
                    "mana_export.{}.{}.{}",
                    sanitize(module),
                    sanitize(&fname.name),
                    fname.arity
                ),
            );
            g.set_initializer(&init);
            g.set_constant(true);
            g.set_alignment(8);
            g.set_section(Some(&table_section("mana_exports")));
            g.set_linkage(Linkage::Internal);
            used.push(g.as_pointer_value());
        }
        for (name, g) in atoms.iter() {
            let r = self.module.add_global(
                self.ptrt,
                None,
                &format!("mana_atomref.{}", sanitize(name)),
            );
            r.set_initializer(&g.as_pointer_value());
            r.set_constant(true);
            r.set_alignment(8);
            r.set_section(Some(&table_section("mana_atoms")));
            r.set_linkage(Linkage::LinkOnceODR);
            used.push(r.as_pointer_value());
        }
        let arr = self.ptrt.const_array(&used);
        let lu = self.module.add_global(arr.get_type(), None, "llvm.used");
        lu.set_initializer(&arr);
        lu.set_linkage(Linkage::Appending);
        lu.set_section(Some("llvm.metadata"));
    }

    pub(crate) fn emit_object(&self, out: &Path) -> CgResult<()> {
        self.emit_atom_table();
        Target::initialize_native(&InitializationConfig::default())
            .map_err(|e| format!("target init: {}", e))?;
        let triple = TargetMachine::get_default_triple();
        let target = Target::from_triple(&triple).map_err(|e| e.to_string())?;
        let tm = target
            .create_target_machine(
                &triple,
                &TargetMachine::get_host_cpu_name().to_string(),
                &TargetMachine::get_host_cpu_features().to_string(),
                OptimizationLevel::Aggressive,
                RelocMode::PIC,
                CodeModel::Default,
            )
            .ok_or("failed to create target machine")?;
        self.module.set_triple(&triple);
        self.module
            .set_data_layout(&tm.get_target_data().get_data_layout());
        let opts = inkwell::passes::PassBuilderOptions::create();
        self.module
            .run_passes("default<O2>", &tm, opts)
            .map_err(|e| format!("optimization: {}", e))?;
        tm.write_to_file(&self.module, FileType::Object, out)
            .map_err(|e| format!("emit object: {}", e))
    }
}
