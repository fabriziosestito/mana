//! What `erlang:fun_info/1` tells about the funs of a module. The runtime finds the
//! record of a fun by its code address.

use crate::*;

struct FunOrigin<'ctx> {
    code: FunctionValue<'ctx>,
    name: Option<String>,
    arity: usize,
    /// The number of captures that the source names. They come first in the fun.
    env: usize,
}

#[derive(Default)]
pub(crate) struct FunOrigins<'ctx> {
    md5: Option<Vec<u8>>,
    /// The place of each fun in the table of the beam file.
    indices: HashMap<FunName, i64>,
    /// By symbol.
    funs: BTreeMap<String, FunOrigin<'ctx>>,
}

impl FunOrigins<'_> {
    /// Reads `[{'md5',N},{'funs',[{Name,Arity,Index}]}]`.
    pub(crate) fn from_annotation(annotation: &Expr) -> Result<Self, String> {
        let mut origins = FunOrigins::default();
        for fact in list_items(annotation) {
            let Expr::Tuple(pair) = fact else { continue };
            match &pair[..] {
                [Expr::Lit(Literal::Atom(key)), Expr::Lit(md5)] if key == "md5" => {
                    let digits = match md5 {
                        Literal::Int(n) => n.to_string(),
                        Literal::Big(digits) => digits.clone(),
                        _ => continue,
                    };
                    origins.md5 = Some(big_to_bytes(&digits, 16, false)?);
                }
                [Expr::Lit(Literal::Atom(key)), funs] if key == "funs" => {
                    for fun in list_items(funs) {
                        let Expr::Tuple(fields) = fun else { continue };
                        let [Expr::Lit(Literal::Atom(name)), Expr::Lit(Literal::Int(arity)), Expr::Lit(Literal::Int(index))] =
                            &fields[..]
                        else {
                            continue;
                        };
                        let fun = FunName {
                            name: name.clone(),
                            arity: *arity as usize,
                        };
                        origins.indices.insert(fun, *index);
                    }
                }
                _ => {}
            }
        }
        Ok(origins)
    }
}

fn list_items(list: &Expr) -> impl Iterator<Item = &Expr> {
    let mut rest = list;
    std::iter::from_fn(move || match rest {
        Expr::Cons(head, tail) => {
            rest = tail;
            Some(&**head)
        }
        _ => None,
    })
}

impl<'ctx, 'p> Cg<'ctx, 'p> {
    pub(crate) fn note_fun(
        &self,
        code: FunctionValue<'ctx>,
        name: Option<&str>,
        arity: usize,
        captures: &[String],
    ) {
        let symbol = code.get_name().to_string_lossy().into_owned();
        let origin = FunOrigin {
            code,
            name: name.map(str::to_string),
            arity,
            env: captures.iter().filter(|c| !is_closure_var(c)).count(),
        };
        self.fun_origins.borrow_mut().funs.insert(symbol, origin);
    }

    /// One record for each fun: the code, the module, the name and its length, the
    /// size of the environment, the index or -1, and the digest of the module or
    /// null. `FunOrigin` in the runtime reads them.
    pub(crate) fn emit_fun_origins(&self) -> CgResult<Vec<PointerValue<'ctx>>> {
        let origins = self.fun_origins.borrow();
        let null = self.ptrt.const_null();
        let md5 = match &origins.md5 {
            Some(md5) if !origins.funs.is_empty() => self.static_bytes(md5)?,
            _ => null,
        };
        let module = self.atom_global(&self.module_name).as_pointer_value();
        let mut records = Vec::new();
        for (symbol, origin) in &origins.funs {
            let name = origin.name.as_deref().unwrap_or_default();
            let index = origins.indices.get(&FunName {
                name: name.to_string(),
                arity: origin.arity,
            });
            let number = |n: i64| self.i64t.const_int(n as u64, true);
            let init = self.ctx.const_struct(
                &[
                    origin.code.as_global_value().as_pointer_value().into(),
                    module.into(),
                    self.static_bytes(name.as_bytes())?.into(),
                    number(name.len() as i64).into(),
                    number(origin.env as i64).into(),
                    number(index.copied().unwrap_or(-1)).into(),
                    md5.into(),
                ],
                false,
            );
            records.push((symbol.clone(), init));
        }
        // The entry module anchors the section, so its __start/__stop symbols
        // always exist.
        if self.is_entry_module.get() {
            let zero = self.i64t.const_zero();
            let init = [
                null.into(),
                null.into(),
                null.into(),
                zero.into(),
                zero.into(),
                zero.into(),
                null.into(),
            ];
            records.push(("anchor".into(), self.ctx.const_struct(&init, false)));
        }
        Ok(records
            .into_iter()
            .map(|(symbol, init)| {
                let name = format!("mana_fun_origin.{symbol}");
                let g = self.module.add_global(init.get_type(), None, &name);
                g.set_initializer(&init);
                g.set_constant(true);
                g.set_alignment(8);
                g.set_section(Some(&table_section("mana_funs")));
                g.set_linkage(Linkage::Internal);
                g.as_pointer_value()
            })
            .collect())
    }
}
