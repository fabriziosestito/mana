use super::*;

use corosensei::stack::Stack;

pub(crate) struct OldSpace {
    pub(crate) chunks: Vec<Chunk>,
}

impl OldSpace {
    pub(crate) fn alloc(&mut self, words: usize, used: &AtomicUsize) -> *mut u64 {
        if let Some(chunk) = self.chunks.last_mut() {
            unsafe {
                if chunk.top.add(words) <= chunk.end {
                    let p = chunk.top;
                    chunk.top = chunk.top.add(words);
                    used.fetch_add(words, Ordering::Relaxed);
                    return p;
                }
            }
        }
        let chunk_words = usize::max(
            self.chunks.last().map_or(OLD_CHUNK_WORDS, |c| c.words * 2),
            words,
        );
        let start = alloc_space(chunk_words);
        self.chunks.push(Chunk {
            start,
            top: unsafe { start.add(words) },
            end: unsafe { start.add(chunk_words) },
            words: chunk_words,
        });
        used.fetch_add(words, Ordering::Relaxed);
        start
    }
}

#[derive(Clone, Copy, PartialEq)]
pub(crate) enum PState {
    Runnable,
    Running,
    Waiting(Option<Instant>),
}

pub(crate) type ProcCoro = Coroutine<(), (), u64, DefaultStack>;

pub(crate) struct Process {
    pub(crate) home: usize,
    /// None before the first run and while the process hibernates or runs.
    pub(crate) coro: Option<ProcCoro>,
    /// The lowest address of the stack, where its guard page starts.
    pub(crate) stack_guard: usize,
    pub(crate) yielder: *const Yielder<(), ()>,
    pub(crate) saved_roots: u64,
    pub(crate) saved_exc_class: u64,
    pub(crate) saved_exc_reason: u64,
    pub(crate) ingress: SegQueue<Incoming>,
    pub(crate) private: std::collections::VecDeque<u64>,
    pub(crate) cursor: usize,
    pub(crate) state: Mutex<PState>,
    pub(crate) pending_closure: Option<Promoted>,
    /// The process hibernates: it gives up its stack, and `pending_closure`
    /// runs when a message is there.
    pub(crate) hibernating: bool,
    pub(crate) lstate: Mutex<LinkState>,
    pub(crate) pdict: Mutex<Vec<(u64, u64)>>,
    pub(crate) dirty: std::sync::atomic::AtomicBool,
    /// Set by `process_death` before it releases what the process owns. See
    /// `is_open`.
    pub(crate) closing: AtomicBool,
    /// The current receive has clauses and reads the mailbox.
    pub(crate) recv_scanning: bool,
    pub(crate) recv_deadline: Option<Instant>,
    /// Set once. `process_death` then ends the aliases of the process.
    pub(crate) has_aliases: bool,
    /// Set once. `process_death` then closes the sockets of the process.
    pub(crate) owns_sockets: AtomicBool,
    /// Set once. `process_death` then releases the ets tables that the process
    /// fixed.
    pub(crate) fixes_tables: AtomicBool,
    /// Set once. `process_death` then looks for the ports of the process.
    pub(crate) has_ports: AtomicBool,
    /// Set once. `process_death` then closes the files of the process.
    pub(crate) owns_files: AtomicBool,
    pub(crate) origin: Origin,
    /// The reductions of the slices that ended.
    pub(crate) reductions: AtomicU64,
    /// Where `message_queue` finds the answer of another scheduler.
    pub(crate) queue_reply: Mutex<Option<Option<QueueInfo>>>,
}

/// What `process_info` tells of the start of a process, and its settings.
pub(crate) struct Origin {
    pub(crate) parent: Option<usize>,
    pub(crate) module: u64,
    pub(crate) function: u64,
    pub(crate) arity: usize,
    pub(crate) priority: AtomicU64,
    pub(crate) message_queue_data: AtomicU64,
    pub(crate) max_heap_size: ProcessLimit,
    /// The setting only. No process saves its calls.
    pub(crate) save_calls: AtomicU64,
    /// The pid of the group leader, or 0 for the one of the runtime.
    pub(crate) group_leader: AtomicU64,
}

impl Origin {
    /// The origin of a process that starts with a fun.
    pub(crate) fn fun(parent: Option<usize>) -> Origin {
        Origin {
            parent,
            module: atom_intern(b"erlang"),
            function: atom_intern(b"apply"),
            arity: 2,
            priority: AtomicU64::new(known().normal),
            message_queue_data: AtomicU64::new(atom_intern(b"on_heap")),
            max_heap_size: ProcessLimit::new(HeapLimit::of_system()),
            save_calls: AtomicU64::new(TAG_SMALL),
            group_leader: AtomicU64::new(0),
        }
    }
}

impl Process {
    pub(crate) fn new(
        home: usize,
        coro: Option<(ProcCoro, usize)>,
        pending_closure: Option<Promoted>,
        origin: Origin,
    ) -> Process {
        let (coro, stack_guard) = coro.unzip();
        Process {
            home,
            coro,
            stack_guard: stack_guard.unwrap_or(0),
            yielder: std::ptr::null(),
            saved_roots: 0,
            saved_exc_class: 0,
            saved_exc_reason: 0,
            ingress: SegQueue::new(),
            private: VecDeque::new(),
            cursor: 0,
            state: Mutex::new(PState::Runnable),
            pending_closure,
            hibernating: false,
            lstate: Mutex::new(LinkState::default()),
            pdict: Mutex::new(Vec::new()),
            dirty: AtomicBool::new(true),
            closing: AtomicBool::new(false),
            recv_scanning: false,
            recv_deadline: None,
            has_aliases: false,
            owns_sockets: AtomicBool::new(false),
            fixes_tables: AtomicBool::new(false),
            owns_files: AtomicBool::new(false),
            has_ports: AtomicBool::new(false),
            origin,
            reductions: AtomicU64::new(0),
            queue_reply: Mutex::new(None),
        }
    }
}

/// A message on its way into the mailbox.
pub(crate) struct Incoming {
    pub(crate) message: u64,
    /// The alias that it was sent to, or 0.
    pub(crate) alias: u64,
}

pub(crate) struct Watcher {
    pub(crate) ref_id: u64,
    pub(crate) pid: usize,
    /// The registered name that the watcher monitored.
    pub(crate) name: Option<u64>,
    /// The first element of the message.
    pub(crate) tag: Block,
    /// The monitor came after the exit signal, so the reason is `noproc`.
    pub(crate) late: bool,
}

pub(crate) struct Monitoring {
    pub(crate) ref_id: u64,
    pub(crate) pid: usize,
    /// The registered name that the owner monitored.
    pub(crate) name: Option<u64>,
}

#[derive(Default)]
pub(crate) struct LinkState {
    pub(crate) links: Vec<usize>,
    /// The links that came after the exit signal. Their reason is `noproc`.
    pub(crate) late_links: Vec<usize>,
    pub(crate) monitors_on_me: Vec<Watcher>,
    pub(crate) monitoring: Vec<Monitoring>,
    pub(crate) trap_exit: bool,
    pub(crate) pending_kill: Option<Promoted>,
    /// `process_death` took the links and monitors. A later one gets `noproc`.
    pub(crate) dead: bool,
    /// The processes to wake when the process is out of the table.
    pub(crate) end_waiters: Vec<usize>,
}

pub(crate) struct ProcessCell(pub(crate) UnsafeCell<Process>);

unsafe impl Send for ProcessCell {}

unsafe impl Sync for ProcessCell {}

pub(crate) struct SchedShared {
    pub(crate) inject: SegQueue<usize>,
    /// New processes of this scheduler. A minor collection moves them to
    /// `ProcCtx::homed`.
    pub(crate) newborn: SegQueue<usize>,
    /// Questions about the processes of this scheduler.
    pub(crate) queue_requests: SegQueue<QueueRequest>,
    pub(crate) counters: Counters,
    /// The value of `Global::epoch` when the scheduler last held no reference
    /// to a process, or `IDLE_EPOCH` while it sleeps.
    pub(crate) epoch: AtomicU64,
    /// The epoch of the oldest `Pin` of the scheduler, or `NO_PIN`.
    pub(crate) pin: AtomicU64,
    pub(crate) cv: Condvar,
    pub(crate) cv_m: Mutex<bool>,
    pub(crate) ctx_addr: AtomicUsize,
}

pub(crate) struct StwState {
    pub(crate) collecting: bool,
    pub(crate) parked: usize,
    pub(crate) gen: u64,
}

pub(crate) struct Global {
    pub(crate) n_scheds: usize,
    pub(crate) stw_flag: AtomicBool,
    pub(crate) scheds: Vec<SchedShared>,
    pub(crate) procs: RwLock<Vec<Option<&'static ProcessCell>>>,
    pub(crate) old: Mutex<OldSpace>,
    pub(crate) old_used: AtomicUsize,
    pub(crate) old_limit: AtomicUsize,
    pub(crate) stw: Mutex<StwState>,
    pub(crate) stw_cv: Condvar,
    pub(crate) spawn_rr: AtomicUsize,
    /// The number of dead processes.
    pub(crate) epoch: AtomicU64,
    pub(crate) shutdown: AtomicBool,
    pub(crate) gc_log: bool,
    pub(crate) gc_poison: bool,
    pub(crate) gc_verify: bool,
}

#[repr(C)]
pub struct ProcCtx {
    pub heap_top: *mut u64,
    pub heap_end: *mut u64,
    pub roots_head: u64,
    pub exc_class: u64,
    pub exc_reason: u64,
    pub reductions: i64,
    pub argv_spill: *mut u64,
    pub(crate) nursery_start: *mut u64,
    pub(crate) nursery_words: usize,
    pub(crate) global: &'static Global,
    pub(crate) sched_id: usize,
    pub(crate) run_q: VecDeque<usize>,
    /// The deadlines of the processes that are parked on this scheduler. The
    /// entry of a killed process stays until its deadline.
    pub(crate) deadlines: BTreeSet<(Instant, usize)>,
    pub(crate) current: usize,
    pub(crate) current_cell: usize,
    /// The processes of this scheduler, and the dead ones since the last minor
    /// collection.
    pub(crate) homed: Vec<usize>,
    /// Dead processes, each with the epoch that every scheduler must reach
    /// before it is safe to free.
    pub(crate) retired: VecDeque<(u64, &'static ProcessCell)>,
    /// `(address, is_cons)` of what `mana_rt_alloc_reason` has allocated since the
    /// last minor collection. No other old term can have young fields.
    pub(crate) fresh_reasons: Vec<(usize, bool)>,
    pub(crate) free_stacks: FreeStacks,
    pub(crate) error_site: Option<ErrorSite>,
    /// The place of `heap_top` since when the allocations of the current
    /// process are not counted, or null if the process has no heap limit.
    pub(crate) watched_from: *mut u64,
}

const _: () = {
    use std::mem::offset_of;
    assert!(offset_of!(ProcCtx, heap_top) == CTX_HEAP_TOP as usize * 8);
    assert!(offset_of!(ProcCtx, heap_end) == CTX_HEAP_END as usize * 8);
    assert!(offset_of!(ProcCtx, roots_head) == CTX_ROOTS as usize * 8);
    assert!(offset_of!(ProcCtx, exc_class) == CTX_EXC_CLASS as usize * 8);
    assert!(offset_of!(ProcCtx, exc_reason) == CTX_EXC_REASON as usize * 8);
    assert!(offset_of!(ProcCtx, reductions) == CTX_REDUCTIONS as usize * 8);
    assert!(offset_of!(ProcCtx, argv_spill) == CTX_ARGV_SPILL as usize * 8);
};

pub(crate) fn proc_ref(g: &Global, pid: usize) -> Option<&'static ProcessCell> {
    g.procs.read().get(pid).copied().flatten()
}

/// Whether the process can still get a name, a table, or another resource. Ask
/// under the lock of the resource, or after the resource has its new owner:
/// `process_death` closes the process before it looks for the resources.
pub(crate) fn is_open(g: &Global, pid: usize) -> bool {
    proc_ref(g, pid).is_some_and(|cell| !unsafe { &*cell.0.get() }.closing.load(Ordering::SeqCst))
}

/// The processes that have not begun to exit.
pub(crate) fn open_processes(g: &Global) -> Vec<usize> {
    let procs = g.procs.read();
    let open = |p: &Option<&ProcessCell>| {
        p.is_some_and(|cell| !unsafe { &*cell.0.get() }.closing.load(Ordering::SeqCst))
    };
    let open = procs.iter().enumerate().filter(|(_, p)| open(p));
    open.map(|(id, _)| id).collect()
}

#[allow(clippy::mut_from_ref)]
pub(crate) unsafe fn proc_mut(cell: &ProcessCell) -> &mut Process {
    unsafe { &mut *cell.0.get() }
}

pub(crate) static REF_COUNTER: AtomicUsize = AtomicUsize::new(1);

#[no_mangle]
pub extern "C" fn mana_rt_init() -> *mut ProcCtx {
    let n: usize = std::env::var("MANA_SCHEDULERS")
        .ok()
        .and_then(|s| s.parse().ok())
        .filter(|&n| (1..=1024).contains(&n))
        .unwrap_or(1);
    let global: &'static Global = Box::leak(Box::new(Global {
        n_scheds: n,
        stw_flag: AtomicBool::new(false),
        scheds: (0..n)
            .map(|_| SchedShared {
                inject: SegQueue::new(),
                newborn: SegQueue::new(),
                queue_requests: SegQueue::new(),
                counters: Counters::default(),
                epoch: AtomicU64::new(0),
                pin: AtomicU64::new(NO_PIN),
                cv: Condvar::new(),
                cv_m: Mutex::new(false),
                ctx_addr: AtomicUsize::new(0),
            })
            .collect(),
        procs: RwLock::new(Vec::new()),
        old: Mutex::new(OldSpace { chunks: Vec::new() }),
        old_used: AtomicUsize::new(0),
        old_limit: AtomicUsize::new(OLD_LIMIT_INIT),
        stw: Mutex::new(StwState {
            collecting: false,
            parked: 0,
            gen: 0,
        }),
        stw_cv: Condvar::new(),
        spawn_rr: AtomicUsize::new(1),
        epoch: AtomicU64::new(0),
        shutdown: AtomicBool::new(false),
        gc_log: std::env::var_os("MANA_GC_LOG").is_some(),
        gc_poison: cfg!(debug_assertions) || std::env::var_os("MANA_GC_POISON").is_some(),
        gc_verify: std::env::var_os("MANA_GC_VERIFY").is_some(),
    }));
    new_sched_ctx(global, 0)
}

pub(crate) fn new_sched_ctx(global: &'static Global, sched_id: usize) -> *mut ProcCtx {
    let nwords = initial_nursery_words();
    let nursery = alloc_space(nwords);
    let ctx = Box::into_raw(Box::new(ProcCtx {
        heap_top: nursery,
        heap_end: unsafe { nursery.add(nwords) },
        roots_head: 0,
        exc_class: 0,
        exc_reason: 0,
        reductions: REDUCTIONS_PER_SLICE,
        argv_spill: Box::into_raw(Box::new([0u64; ARGV_SPILL_WORDS + NREG])) as *mut u64,
        nursery_start: nursery,
        nursery_words: nwords,
        global,
        sched_id,
        run_q: VecDeque::new(),
        deadlines: BTreeSet::new(),
        current: usize::MAX,
        current_cell: 0,
        homed: Vec::new(),
        retired: VecDeque::new(),
        fresh_reasons: Vec::new(),
        free_stacks: FreeStacks::default(),
        error_site: None,
        watched_from: std::ptr::null_mut(),
    }));
    global.scheds[sched_id]
        .ctx_addr
        .store(ctx as usize, Ordering::Release);
    ctx
}

pub(crate) fn wake_sched(g: &Global, id: usize) {
    let s = &g.scheds[id];
    let mut pending = s.cv_m.lock();
    *pending = true;
    s.cv.notify_all();
}

/// All that the reactor and timer threads can do to the schedulers. A
/// collection does not stop these threads, so they must not reach a process, a
/// run queue, or the heap.
#[derive(Clone, Copy)]
pub(crate) struct Notifier(&'static Global);

impl Notifier {
    pub(crate) fn new(global: &'static Global) -> Notifier {
        Notifier(global)
    }

    /// A scheduler moves the message to the process at its next safepoint.
    pub(crate) fn deliver(self, pid: usize, msg: Block) {
        TIMER_DELIVERIES.push((pid, msg));
        self.wake_all();
    }

    pub(crate) fn wake_all(self) {
        for id in 0..self.0.n_scheds {
            wake_sched(self.0, id);
        }
    }
}

pub(crate) fn register_process(g: &Global, p: Process) -> usize {
    let home = p.home;
    let cell: &'static ProcessCell = Box::leak(Box::new(ProcessCell(UnsafeCell::new(p))));
    let id = {
        let mut tab = g.procs.write();
        tab.push(Some(cell));
        tab.len() - 1
    };
    g.scheds[home].newborn.push(id);
    id
}

const IDLE_EPOCH: u64 = u64::MAX;

/// Takes the process out of the table, and frees it when no scheduler can hold
/// a reference from `proc_ref`. A reference must not outlive a suspend.
pub(crate) fn retire_process(ctx: &mut ProcCtx, pid: usize) {
    let g = ctx.global;
    let cell = g.procs.write()[pid].take();
    let epoch = g.epoch.fetch_add(1, Ordering::SeqCst) + 1;
    ctx.retired.extend(cell.map(|cell| (epoch, cell)));
}

/// Call this only where the scheduler holds no reference to a process.
fn reclaim_processes(ctx: &mut ProcCtx) {
    let g = ctx.global;
    let epoch = g.epoch.load(Ordering::SeqCst);
    let mine = &g.scheds[ctx.sched_id].epoch;
    if mine.load(Ordering::Relaxed) != epoch {
        mine.store(epoch, Ordering::SeqCst);
        std::sync::atomic::fence(Ordering::SeqCst);
    }
    if ctx.retired.is_empty() {
        return;
    }
    std::sync::atomic::fence(Ordering::SeqCst);
    let epochs = g.scheds.iter().map(|s| s.epoch.load(Ordering::SeqCst));
    let reached = epochs.min().unwrap_or(0);
    while let Some(&(epoch, cell)) = ctx.retired.front() {
        if epoch > reached {
            return;
        }
        ctx.retired.pop_front();
        drop(unsafe { Box::from_raw(cell as *const ProcessCell as *mut ProcessCell) });
    }
}

/// Returns a coroutine and the lowest address of its stack.
fn coroutine_with_stack(
    stack: DefaultStack,
    body: impl FnOnce(&Yielder<(), ()>, ()) -> u64 + 'static,
) -> (ProcCoro, usize) {
    let guard = stack.limit().get();
    (Coroutine::with_stack(stack, body), guard)
}

/// A coroutine that runs the `pending_closure` of a process.
fn make_coroutine(global: &'static Global, home: usize, stack: DefaultStack) -> (ProcCoro, usize) {
    coroutine_with_stack(stack, move |yielder, _| {
        let ctx = global.scheds[home].ctx_addr.load(Ordering::Acquire) as *mut ProcCtx;
        let ctx_ref = unsafe { &mut *ctx };
        cur_proc(ctx_ref).yielder = yielder as *const _;
        let p = cur_proc(ctx_ref);
        let cl = p.pending_closure.take().expect("spawned process").term();
        let header = unsafe { *((cl & !TAG_MASK) as *const u64) };
        if header & 0xff == KIND_TUPLE {
            let tp = cl as *const u64;
            let (m, f, a) = unsafe { (*tp.add(1), *tp.add(2), *tp.add(3)) };
            mana_rt_apply3(ctx, m, f, a)
        } else {
            apply_fun(ctx_ref, cl, &[])
        }
    })
}

/// A coroutine for a process of the runtime. `body` returns the result of the
/// process, as a compiled function does.
pub(crate) fn make_native_coroutine(
    global: &'static Global,
    home: usize,
    body: impl FnOnce(&mut ProcCtx) -> u64 + 'static,
) -> (ProcCoro, usize) {
    coroutine_with_stack(new_stack(STACK_BYTES), move |yielder, _| {
        let ctx = global.scheds[home].ctx_addr.load(Ordering::Acquire) as *mut ProcCtx;
        let ctx = unsafe { &mut *ctx };
        cur_proc(ctx).yielder = yielder as *const _;
        body(ctx)
    })
}

#[no_mangle]
pub extern "C" fn mana_rt_run(ctx: *mut ProcCtx, entry: extern "C" fn(*mut ProcCtx) -> u64) -> u64 {
    let global = unsafe { (*ctx).global };
    install_overflow_handler();
    install_signal_handlers(Notifier::new(global));

    {
        let coro = coroutine_with_stack(new_stack(ROOT_STACK_BYTES), move |yielder, _| {
            let ctx = global.scheds[0].ctx_addr.load(Ordering::Acquire) as *mut ProcCtx;
            let ctx_ref = unsafe { &mut *ctx };
            cur_proc(ctx_ref).yielder = yielder as *const _;
            start_servers(ctx_ref);
            let v = entry(ctx);
            finish_entry(ctx_ref, v)
        });
        let pid = register_process(global, Process::new(0, Some(coro), None, Origin::fun(None)));
        debug_assert_eq!(pid, 0);
        unsafe { (*ctx).run_q.push_back(0) };
    }

    for id in 1..global.n_scheds {
        std::thread::spawn(move || {
            let ctx = new_sched_ctx(global, id);
            scheduler_loop(unsafe { &mut *ctx }, None);
        });
    }

    let mut root_result: u64 = 0;
    scheduler_loop(unsafe { &mut *ctx }, Some(&mut root_result));
    global.shutdown.store(true, Ordering::Release);
    for id in 1..global.n_scheds {
        wake_sched(global, id);
    }
    root_result
}

pub(crate) fn scheduler_loop(ctx: &mut ProcCtx, mut root_result: Option<&mut u64>) {
    let global = ctx.global;
    install_signal_stack();
    loop {
        if global.shutdown.load(Ordering::Acquire) {
            return;
        }
        reclaim_processes(ctx);
        park_if_stw(ctx);
        // Messages from outside fill the old space without a minor collection.
        major_collect_if_full(ctx);
        drain_timer_deliveries(ctx);
        drain_port_events(ctx);
        drain_io_wakes(ctx);
        drain_io_active(ctx);
        answer_queue_requests(ctx);

        // On every pass: a busy run queue must not hold back the other wakes.
        wake_expired(ctx);
        while let Some(pid) = global.scheds[ctx.sched_id].inject.pop() {
            ctx.run_q.push_back(pid);
        }
        let next = ctx.run_q.pop_front();
        let counters = &global.scheds[ctx.sched_id].counters;
        let queued = ctx.run_q.len() as u64;
        counters.queued.store(queued, Ordering::Relaxed);
        let Some(pid) = next else {
            exit_if_stopped();
            idle_wait(ctx);
            continue;
        };
        let Some(cell) = proc_ref(global, pid) else {
            continue;
        };
        let p = unsafe { proc_mut(cell) };
        let killed = p.lstate.lock().pending_kill;
        if let Some(reason) = killed {
            if end_killed(ctx, pid, reason, root_result.as_deref_mut()) {
                return;
            }
            continue;
        }
        {
            let mut st = p.state.lock();
            if *st != PState::Runnable {
                continue;
            }
            *st = PState::Running;
        }
        if p.hibernating && !end_hibernation(ctx, pid, p) {
            continue;
        }
        ctx.roots_head = p.saved_roots;
        ctx.exc_class = p.saved_exc_class;
        ctx.exc_reason = p.saved_exc_reason;
        ctx.error_site = None;
        ctx.reductions = REDUCTIONS_PER_SLICE;
        ctx.current = pid;
        ctx.current_cell = (cell as *const ProcessCell) as usize;

        let mut coro = p.coro.take().unwrap_or_else(|| {
            let (coro, guard) = make_coroutine(global, p.home, ctx.free_stacks.take());
            p.stack_guard = guard;
            coro
        });
        counters.running.store(true, Ordering::Relaxed);
        enter_stack(p.stack_guard, pid);
        watch_heap(ctx);
        let resumed = coro.resume(());
        unwatch_heap(ctx);
        leave_stack();
        exit_if_stopped();
        let spent = (REDUCTIONS_PER_SLICE - ctx.reductions).max(1) as u64;
        p.reductions.fetch_add(spent, Ordering::Relaxed);
        counters.reductions.fetch_add(spent, Ordering::Relaxed);
        counters.context_switches.fetch_add(1, Ordering::Relaxed);
        counters.running.store(false, Ordering::Relaxed);
        match resumed {
            CoroutineResult::Yield(()) => {
                if p.hibernating {
                    // As in `process_death`, without an unwind.
                    unsafe { coro.force_reset() };
                    ctx.free_stacks.give(coro);
                    ctx.roots_head = 0;
                } else {
                    p.coro = Some(coro);
                }
                p.saved_roots = ctx.roots_head;
                p.saved_exc_class = ctx.exc_class;
                p.saved_exc_reason = ctx.exc_reason;
                p.dirty.store(true, Ordering::Release);
                let killed = p.lstate.lock().pending_kill;
                if let Some(reason) = killed {
                    if end_killed(ctx, pid, reason, root_result.as_deref_mut()) {
                        return;
                    }
                } else {
                    let mut st = p.state.lock();
                    if *st == PState::Running {
                        *st = PState::Runnable;
                        drop(st);
                        ctx.run_q.push_back(pid);
                    }
                }
            }
            // Its last allocations were too large, and it did not yield since.
            CoroutineResult::Return(_) if p.origin.max_heap_size.reached() => {
                let killed = Promoted::immediate(known().killed);
                if end_killed(ctx, pid, killed, root_result.as_deref_mut()) {
                    return;
                }
            }
            CoroutineResult::Return(v) => {
                ctx.free_stacks.give(coro);
                let reason = if v == EXC_SENTINEL {
                    // BEAM logs an exit only for a process of proc_lib.
                    let quiet = ctx.exc_class == atom_intern(b"exit")
                        && (exit_reason_is_quiet(ctx.exc_reason) || !is_proc_lib(p));
                    let reason = exit_reason(ctx);
                    if pid == 0 || quiet {
                    } else if HAS_LOGGER.load(Ordering::Relaxed) {
                        log_crash(ctx, p, pid, reason);
                    } else {
                        eprintln!(
                            "mana: process <0.{}.0> exited: {} {}",
                            pid,
                            term_text(ctx.exc_class),
                            term_text(ctx.exc_reason)
                        );
                    }
                    reason
                } else {
                    Promoted::immediate(known().normal)
                };
                process_death(ctx, pid, reason);
                if pid == 0 {
                    if let Some(out) = root_result.as_deref_mut() {
                        *out = v;
                    }
                    return;
                }
            }
        }
        ctx.current = usize::MAX;
        // They point into the stack of the process, and a kill frees it. A
        // major collection reads them on every scheduler.
        ctx.roots_head = 0;
        ctx.exc_class = 0;
        ctx.exc_reason = 0;
    }
}

/// Ends a process that a signal ends. Returns whether the program ends too.
fn end_killed(
    ctx: &mut ProcCtx,
    pid: usize,
    reason: Promoted,
    root_result: Option<&mut u64>,
) -> bool {
    process_death(ctx, pid, reason);
    if pid != 0 || init_ends_program() {
        return false;
    }
    // As for an uncaught exit in the main process.
    ctx.exc_class = atom_intern(b"exit");
    ctx.exc_reason = reason.term();
    if halt_after_logs(ctx) {
        return false;
    }
    if let Some(out) = root_result {
        *out = EXC_SENTINEL;
    }
    true
}

/// The reason that the links and monitors see for an uncaught exception.
fn exit_reason(ctx: &mut ProcCtx) -> Promoted {
    let class = ctx.exc_class;
    let mut reason = promote_term(ctx, ctx.exc_reason);
    if class == atom_intern(b"exit") {
        return reason;
    }
    if class == atom_intern(b"throw") {
        let nocatch = Promoted::immediate(atom_intern(b"nocatch"));
        reason = shared_tuple(ctx, &[nocatch, reason]);
    }
    let stacktrace = pending_stacktrace(ctx);
    shared_tuple(ctx, &[reason, stacktrace])
}

/// The message of the emulator to the logger. An exit has none, because
/// `proc_lib` logs it.
fn log_crash(ctx: &mut ProcCtx, p: &Process, pid: usize, reason: Promoted) {
    if ctx.exc_class == atom_intern(b"exit") {
        return;
    }
    let Some(logger) = system_logger(ctx.global) else {
        return;
    };
    let atom = |name| Promoted::immediate(atom_intern(name));
    let leader = p.origin.group_leader.load(Ordering::Relaxed);
    let leader = Promoted::immediate(make_pid(group_leader_id(ctx, leader)));
    let pid = Promoted::immediate(make_pid(pid));
    let micros = (unix_nanos() / 1_000) as u64;
    let format = shared_byte_list(ctx, b"Error in process ~p with exit value:~n~p~n");
    let args = shared_list(ctx, &[pid, reason]);
    let tags = [(&b"emulator"[..], atom(b"true")), (b"tag", atom(b"error"))];
    let tags = shared_atom_map(ctx, &tags);
    let meta = [
        (&b"error_logger"[..], tags),
        (b"gl", leader),
        (b"pid", pid),
        (b"time", Promoted::immediate((micros << 3) | TAG_SMALL)),
    ];
    let meta = shared_atom_map(ctx, &meta);
    let message = shared_tuple(ctx, &[atom(b"log"), atom(b"error"), format, args, meta]);
    push_and_wake(ctx, logger, message);
}

fn wake_expired(ctx: &mut ProcCtx) {
    if ctx.deadlines.is_empty() {
        return;
    }
    let now = Instant::now();
    while let Some(&(deadline, pid)) = ctx.deadlines.first() {
        if deadline > now {
            return;
        }
        ctx.deadlines.pop_first();
        if let Some(cell) = proc_ref(ctx.global, pid) {
            wake(ctx, pid, unsafe { &*cell.0.get() });
        }
    }
}

pub(crate) fn idle_wait(ctx: &mut ProcCtx) {
    let global = ctx.global;
    let s = &global.scheds[ctx.sched_id];
    let mut pending = s.cv_m.lock();
    if *pending {
        *pending = false;
        return;
    }
    let nearest = ctx.deadlines.first();
    let timeout = nearest
        .map(|(dl, _)| dl.saturating_duration_since(Instant::now()))
        .unwrap_or(Duration::from_millis(100));
    s.epoch.store(IDLE_EPOCH, Ordering::SeqCst);
    s.cv.wait_for(&mut pending, timeout);
    // `reclaim_processes` sets the epoch before the next use of a process.
    *pending = false;
}

/// Suspends the current process until another thread or `deadline` wakes it.
/// Returns false, without a suspend, if a message is in the ingress or
/// `still_waiting` is false. Drain the ingress first. A wake does not mean that
/// the event arrived.
///
/// A waker makes its event visible before it reads the state. So the state must
/// be `Waiting` before the two checks: in the other order, an event between
/// them finds `Running` and wakes nothing.
pub(crate) fn park(
    ctx: &mut ProcCtx,
    deadline: Option<Instant>,
    still_waiting: impl FnOnce() -> bool,
) -> bool {
    let p = cur_proc(ctx);
    {
        let mut st = p.state.lock();
        *st = PState::Waiting(deadline);
        if !p.ingress.is_empty() || !still_waiting() {
            *st = PState::Running;
            return false;
        }
    }
    let entry = deadline.map(|dl| (dl, ctx.current));
    ctx.deadlines.extend(entry);
    suspend_current(ctx);
    if let Some(entry) = entry {
        ctx.deadlines.remove(&entry);
    }
    true
}

pub(crate) fn suspend_current(ctx: &mut ProcCtx) {
    let yielder = cur_proc(ctx).yielder;
    unsafe { (*yielder).suspend(()) };
}
