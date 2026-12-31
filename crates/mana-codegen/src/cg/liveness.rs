//! Which variables a call can no longer need.
//!
//! A frame slot is a root for as long as the function runs. So a function that
//! waits in a call would keep each term that it ever bound. Before such a call,
//! codegen clears the slots of the variables that no later code reads.
//!
//! Each read gets a position in the order of evaluation. A variable is dead at a
//! call if it has no read after the call, other than in a clause that excludes
//! the call. A read of a letrec function counts as a read of the closure that holds
//! the variables of the function.

use crate::*;

struct Branch {
    /// The end of the clause.
    end: u32,
    /// The end of all the clauses next to it.
    join: u32,
    parent: Option<usize>,
}

struct Site {
    at: u32,
    branch: Option<usize>,
}

#[derive(Default)]
pub(crate) struct Liveness {
    /// The key is the address of the expression in the body, which does not move
    /// while codegen reads it.
    sites: HashMap<*const Expr, Site>,
    /// In ascending order. A variable without a read has an empty list. Codegen
    /// makes variables of its own, which are not here.
    reads: HashMap<String, Vec<u32>>,
    branches: Vec<Branch>,
}

impl Liveness {
    pub(crate) fn of(body: &Expr, params: &[String]) -> Liveness {
        let mut walk = Walk::default();
        walk.define(params);
        walk.apart(body);
        walk.out
    }

    /// Whether `name` is dead when the call `site` starts. False for an expression
    /// or a variable that is not in the body.
    fn is_dead(&self, site: &Site, name: &str) -> bool {
        let Some(reads) = self.reads.get(name) else {
            return false;
        };
        let read_in = |after: u32, end: u32| {
            let next = reads.partition_point(|&at| at <= after);
            reads.get(next).is_some_and(|&at| at <= end)
        };
        let mut after = site.at;
        let mut branch = site.branch;
        while let Some(i) = branch {
            let Branch { end, join, parent } = self.branches[i];
            if read_in(after, end) {
                return false;
            }
            after = join;
            branch = parent;
        }
        !read_in(after, u32::MAX)
    }
}

#[derive(Default)]
struct Walk {
    out: Liveness,
    at: u32,
    branch: Option<usize>,
}

/// The name of a function among the variables. No variable has a slash in its name.
fn fun_key(f: &FunName) -> String {
    format!("{}/{}", f.name, f.arity)
}

fn free_keys(e: &Expr, bound: &mut HashSet<String>, out: &mut BTreeSet<String>) {
    free_vars(e, bound, out);
    out.extend(free_funs(e).iter().map(fun_key));
}

impl Walk {
    fn read(&mut self, names: Vec<String>) {
        self.at += 1;
        for name in names {
            self.out.reads.entry(name).or_default().push(self.at);
        }
    }

    fn define<'a>(&mut self, names: impl IntoIterator<Item = &'a String>) {
        for name in names {
            self.out.reads.entry(name.clone()).or_default();
        }
    }

    /// Walks an expression whose value codegen reads before it goes on.
    fn apart(&mut self, e: &Expr) {
        let mut held = Vec::new();
        self.walk(e, &mut held);
        self.read(held);
    }

    /// Walks an expression that the clause runs before it is chosen.
    fn test(&mut self, e: &Expr) {
        let mut free = BTreeSet::new();
        free_keys(e, &mut HashSet::new(), &mut free);
        self.read(free.into_iter().collect());
    }

    fn site(&mut self, e: &Expr) {
        let site = Site {
            at: self.at,
            branch: self.branch,
        };
        self.out.sites.insert(e, site);
    }

    /// Walks the clauses that exclude each other. Each one gets the index of its
    /// branch.
    fn branches(&mut self, count: usize, mut clause: impl FnMut(&mut Walk, usize)) {
        let parent = self.branch;
        let first = self.out.branches.len();
        for i in 0..count {
            clause(self, i);
            self.branch = parent;
        }
        let join = self.at;
        for branch in &mut self.out.branches[first..] {
            if branch.parent == parent && branch.join == 0 {
                branch.join = join;
            }
        }
    }

    fn body(&mut self, e: &Expr) {
        let index = self.out.branches.len();
        self.out.branches.push(Branch {
            end: 0,
            join: 0,
            parent: self.branch,
        });
        self.branch = Some(index);
        self.apart(e);
        self.out.branches[index].end = self.at;
    }

    /// Codegen can read a variable that is an operand only after all the operands
    /// next to it. So such a variable goes to `held`, and the caller reads it.
    fn walk(&mut self, e: &Expr, held: &mut Vec<String>) {
        match e {
            Expr::Var(v) => held.push(v.clone()),
            Expr::Lit(_) => {}
            Expr::FunRef { module, fun } => {
                if module.is_none() {
                    held.push(fun_key(fun));
                }
            }
            Expr::Fun(_) => {
                let mut free = BTreeSet::new();
                free_keys(e, &mut HashSet::new(), &mut free);
                held.extend(free);
            }
            Expr::Tuple(items) | Expr::Values(items) => {
                items.iter().for_each(|item| self.walk(item, held))
            }
            Expr::Cons(h, t) => {
                self.walk(h, held);
                self.walk(t, held);
            }
            Expr::Binary(segs) => {
                for s in segs {
                    self.walk(&s.value, held);
                    for size in s.spec.exprs() {
                        self.walk(size, held);
                    }
                }
            }
            Expr::Map { pairs, update } => {
                if let Some(base) = update {
                    self.walk(base, held);
                }
                for (k, _, v) in pairs {
                    self.walk(k, held);
                    self.walk(v, held);
                }
            }
            Expr::Let { vars, arg, body } => {
                self.apart(arg);
                self.define(vars);
                self.walk(body, held);
            }
            Expr::LetRec { defs, body } => {
                let mut free = BTreeSet::new();
                for (_, fun) in defs {
                    let mut bound = fun.params.iter().cloned().collect();
                    free_keys(&fun.body, &mut bound, &mut free);
                }
                self.read(free.into_iter().collect());
                self.walk(body, held);
            }
            Expr::Do(first, then) => {
                self.apart(first);
                self.walk(then, held);
            }
            Expr::Case { arg, clauses } => {
                self.apart(arg);
                self.branches(clauses.len(), |walk, i| {
                    let clause = &clauses[i];
                    for p in &clause.patterns {
                        let mut vars = Vec::new();
                        pattern_vars(p, &mut vars);
                        walk.define(&vars);
                        p.for_each_expr(&mut |x| walk.test(x));
                    }
                    walk.test(&clause.guard);
                    walk.body(&clause.body);
                });
            }
            Expr::Try {
                arg,
                vars,
                body,
                evars,
                handler,
            } => {
                self.apart(arg);
                self.define(vars.iter().chain(evars));
                self.branches(2, |walk, i| walk.body([body, handler][i]));
            }
            Expr::Call { module, name, args }
                if is_bif(module, name, args.len()) || is_native_module(module) =>
            {
                args.iter().for_each(|a| self.walk(a, held))
            }
            Expr::PrimOp { name, args } if name != "recv_wait_timeout" => {
                args.iter().for_each(|a| self.walk(a, held))
            }
            Expr::Call { args, .. } | Expr::PrimOp { args, .. } => self.call(e, args, Vec::new()),
            Expr::Apply { target, args } => {
                let held = match target {
                    ApplyTarget::Var(v) => vec![v.clone()],
                    ApplyTarget::LocalFun(f) => vec![fun_key(f)],
                };
                self.call(e, args, held);
            }
            Expr::CallDyn { module, name, args } => {
                let mut held = Vec::new();
                self.walk(module, &mut held);
                self.walk(name, &mut held);
                self.call(e, args, held);
            }
        }
    }

    fn call(&mut self, e: &Expr, args: &[Expr], mut held: Vec<String>) {
        args.iter().for_each(|a| self.walk(a, &mut held));
        self.read(held);
        self.site(e);
    }
}

impl<'ctx, 'p> Cg<'ctx, 'p> {
    /// Clears the slots that nothing reads after the call `e`. The arguments of the
    /// call are in registers. The names leave the scope, so a read of one is an
    /// error of the build and not of the program.
    pub(crate) fn clear_dead(&self, e: &Expr, scope: &mut Scope<'ctx>) -> CgResult<()> {
        if !self.framed() {
            return Ok(());
        }
        let liveness = self.liveness.borrow();
        let Some(site) = liveness.sites.get(&(e as *const Expr)) else {
            return Ok(());
        };
        // A closure is in use if any function of its group is.
        let mut closures: HashMap<&str, bool> = HashMap::new();
        for (name, fun) in &scope.funs {
            let key = fun_key(name);
            let used = liveness.reads.contains_key(&key) && !liveness.is_dead(site, &key);
            *closures.entry(&fun.closure).or_default() |= used;
        }
        let mut slots = Vec::new();
        let mut live = BTreeSet::new();
        scope.vars.retain(|name, binding| {
            let Binding::Slot(slot) = binding else {
                return true;
            };
            let dead = match closures.get(name.as_str()) {
                Some(used) => !used,
                None => liveness.is_dead(site, name),
            };
            match dead {
                true => slots.push(*slot),
                false => drop(live.insert(*slot)),
            }
            !dead
        });
        // No later code can name a variable that is not in the scope.
        let mut filled = self.filled_slots.borrow_mut();
        slots.extend(filled.iter().filter(|slot| !live.contains(slot)));
        filled.retain(|slot| live.contains(slot));
        slots.sort_unstable();
        slots.dedup();
        let free = self.next_slot.get();
        slots.extend(free..self.used_slot.get().min(self.peak_slot.get()));
        self.used_slot.set(free);
        for slot in slots {
            let p = self.slot_ptr(slot)?;
            let store = self
                .builder
                .build_store(p, self.i64t.const_zero())
                .map_err(be)?;
            let _ = store.set_metadata(self.tbaa_frame, self.tbaa_kind);
        }
        Ok(())
    }
}
