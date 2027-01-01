use crate::*;

/// A Mach-O section name must carry its segment. The runtime reads the bounds
/// of these sections through `section$start$__DATA$<name>`.
pub(crate) fn table_section(name: &str) -> String {
    if cfg!(target_os = "macos") {
        format!("__DATA,{name}")
    } else {
        name.to_string()
    }
}

/// Makes the linker keep one copy of a definition that several modules emit. The
/// symbol is hidden: otherwise dyld looks up every reference to it by name each
/// time the program starts.
pub(crate) fn share(global: GlobalValue) {
    global.set_linkage(Linkage::LinkOnceODR);
    global.set_visibility(GlobalVisibility::Hidden);
}

/// `const_term` builds such a term as a constant.
pub(crate) fn is_static_term(e: &Expr) -> bool {
    let mut tail = e;
    while let Expr::Cons(head, rest) = tail {
        if !is_static_term(head) {
            return false;
        }
        tail = rest;
    }
    match tail {
        Expr::Lit(l) => !matches!(l, Literal::Big(_)),
        Expr::Binary(segs) => binary_all_const(segs),
        Expr::Tuple(items) => items.iter().all(is_static_term),
        Expr::Map {
            pairs,
            update: None,
        } => {
            pairs.iter().all(|(_, _, v)| is_static_term(v))
                && flat_literal_keys(pairs).is_some_and(|(_, sorted)| sorted.len() <= MAP_FLAT_MAX)
        }
        _ => false,
    }
}

/// The keys of a map literal as they are written, and sorted without duplicates.
/// `None` if the order of a key is not known here.
pub(crate) fn flat_literal_keys(
    pairs: &[(Expr, MapAssoc, Expr)],
) -> Option<(Vec<&Literal>, Vec<&Literal>)> {
    let keys = pairs.iter().map(|(k, _, _)| match k {
        Expr::Lit(l @ (Literal::Int(_) | Literal::Atom(_) | Literal::Nil)) => Some(l),
        _ => None,
    });
    let keys: Vec<&Literal> = keys.collect::<Option<_>>()?;
    let mut sorted = keys.clone();
    sorted.sort_by(|a, b| lit_key_ord(a, b));
    sorted.dedup();
    Some((keys, sorted))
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
                share(g);
                atoms.insert(name.to_string(), g);
                g
            }
        }
    }

    pub(crate) fn atom_term(&self, name: &str) -> CgResult<IntValue<'ctx>> {
        Ok(self
            .atom_global(name)
            .as_pointer_value()
            .const_to_int(self.i64t)
            .const_add(self.i64t.const_int(TAG_ATOM, false)))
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
                share(g);
                g
            }
        };
        Ok(g.as_pointer_value().const_to_int(self.i64t))
    }

    pub(crate) fn const_term(
        &self,
        f: FunctionValue<'ctx>,
        e: &Expr,
    ) -> CgResult<Option<IntValue<'ctx>>> {
        if !is_static_term(e) {
            return Ok(None);
        }
        self.static_term(f, e).map(Some)
    }

    fn static_term(&self, f: FunctionValue<'ctx>, e: &Expr) -> CgResult<IntValue<'ctx>> {
        Ok(match e {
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
            Expr::Binary(segs) => {
                let mut scope = Scope::default();
                self.compile_binary_construct(f, segs, &mut scope)?
            }
            Expr::Tuple(items) => {
                let mut words = vec![self
                    .i64t
                    .const_int(((items.len() as u64) << 8) | KIND_TUPLE, false)];
                for it in items {
                    words.push(self.static_term(f, it)?);
                }
                self.const_boxed("mana_tup", &words, 0)
            }
            Expr::Map {
                pairs,
                update: None,
            } => {
                let (keys, sorted) = flat_literal_keys(pairs).expect("the keys of a static map");
                let n = sorted.len();
                let mut words = vec![self.i64t.const_int(((n as u64) << 8) | KIND_MAP, false)];
                for key in &sorted {
                    words.push(self.compile_literal(key)?);
                }
                words.resize(1 + 2 * n, self.nil());
                // The last of equal keys wins.
                for (key, (_, _, v)) in keys.iter().zip(pairs) {
                    let at = sorted.binary_search_by(|s| lit_key_ord(s, key));
                    let at = at.expect("literal key in sorted set");
                    words[1 + n + at] = self.static_term(f, v)?;
                }
                self.const_boxed("mana_map", &words, 0)
            }
            // A loop, because a literal list can be too long for the stack.
            Expr::Cons(..) => {
                let mut heads = Vec::new();
                let mut tail = e;
                while let Expr::Cons(head, rest) = tail {
                    heads.push(head);
                    tail = rest;
                }
                let mut list = self.static_term(f, tail)?;
                for head in heads.into_iter().rev() {
                    let head = self.static_term(f, head)?;
                    list = self.const_boxed("mana_cons", &[head, list], TAG_CONS);
                }
                list
            }
            other => return Err(format!("internal: not a static term: {other:.60?}")),
        })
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
                share(g);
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
    pub(crate) fn emit_atom_table(&self) -> CgResult<()> {
        let fun_origins = self.emit_fun_origins()?;
        let atoms = self.atoms.borrow();
        if atoms.is_empty() {
            return Ok(());
        }
        // The entry module anchors the section, so its __start/__stop symbols
        // always exist.
        let mut used: Vec<PointerValue<'ctx>> = Vec::with_capacity(atoms.len());
        used.extend(fun_origins);
        let anchor = self.is_entry_module.get().then(|| self.nil());
        if let Some(list) = self.attributes.get().or(anchor) {
            let module = atoms[self.module_name.as_str()].as_pointer_value();
            let init = self.ctx.const_struct(&[module.into(), list.into()], false);
            let name = format!("mana_attributes.{}", sanitize(&self.module_name));
            let g = self.module.add_global(init.get_type(), None, &name);
            g.set_initializer(&init);
            g.set_constant(true);
            g.set_alignment(8);
            g.set_section(Some(&table_section("mana_attributes")));
            g.set_linkage(Linkage::Internal);
            used.push(g.as_pointer_value());
        }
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
        // The order of a hash map would change the object file.
        for (name, g) in atoms.iter().collect::<BTreeMap<_, _>>() {
            let r = self.module.add_global(
                self.ptrt,
                None,
                &format!("mana_atomref.{}", sanitize(name)),
            );
            r.set_initializer(&g.as_pointer_value());
            r.set_constant(true);
            r.set_alignment(8);
            r.set_section(Some(&table_section("mana_atoms")));
            share(r);
            used.push(r.as_pointer_value());
        }
        let arr = self.ptrt.const_array(&used);
        let lu = self.module.add_global(arr.get_type(), None, "llvm.used");
        lu.set_initializer(&arr);
        lu.set_linkage(Linkage::Appending);
        lu.set_section(Some("llvm.metadata"));
        Ok(())
    }

    pub(crate) fn emit_object(&self, out: &Path) -> CgResult<()> {
        self.emit_atom_table()?;
        Target::initialize_native(&InitializationConfig::default())
            .map_err(|e| format!("target init: {}", e))?;
        let triple = TargetMachine::get_default_triple();
        let target = Target::from_triple(&triple).map_err(|e| e.to_string())?;
        let (cpu, features) = crate::driver::target_cpu();
        let tm = target
            .create_target_machine(
                &triple,
                &cpu,
                &features,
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
