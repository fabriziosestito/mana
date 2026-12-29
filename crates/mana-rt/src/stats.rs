//! `statistics/1` and `system_info/1`. Badarg is for the items that BEAM does
//! not have. An item that has no meaning here raises an error with its name.

use super::*;

/// What one scheduler counts. Only that scheduler writes.
#[derive(Default)]
pub(crate) struct Counters {
    pub(crate) context_switches: AtomicU64,
    pub(crate) reductions: AtomicU64,
    pub(crate) collections: AtomicU64,
    pub(crate) words_reclaimed: AtomicU64,
    /// The length of the run queue at the last pass of the scheduler.
    pub(crate) queued: AtomicU64,
    pub(crate) running: AtomicBool,
}

/// The bytes that ports and sockets read and wrote.
pub(crate) static INPUT_BYTES: AtomicU64 = AtomicU64::new(0);
pub(crate) static OUTPUT_BYTES: AtomicU64 = AtomicU64::new(0);

fn int(v: u64) -> Promoted {
    Promoted::immediate((v << 3) | TAG_SMALL)
}

fn atom(name: &[u8]) -> Promoted {
    Promoted::immediate(atom_intern(name))
}

fn boolean(v: bool) -> Promoted {
    let k = known();
    Promoted::immediate(if v { k.true_a } else { k.false_a })
}

fn pair(ctx: &mut ProcCtx, a: Promoted, b: Promoted) -> Promoted {
    shared_tuple(ctx, &[a, b])
}

fn total(ctx: &ProcCtx, counter: impl Fn(&Counters) -> &AtomicU64) -> u64 {
    let scheds = ctx.global.scheds.iter();
    scheds
        .map(|s| counter(&s.counters).load(Ordering::Relaxed))
        .sum()
}

/// `{Total, SinceLastCall}`. `last` holds the total of the last call.
fn since_last(ctx: &mut ProcCtx, total: u64, last: &AtomicU64) -> Promoted {
    let last = last.swap(total, Ordering::Relaxed);
    pair(ctx, int(total), int(total.saturating_sub(last)))
}

/// The milliseconds of CPU time.
fn cpu_time() -> u64 {
    let mut usage: libc::rusage = unsafe { std::mem::zeroed() };
    unsafe { libc::getrusage(libc::RUSAGE_SELF, &mut usage) };
    let ms = |t: libc::timeval| t.tv_sec as u64 * 1000 + t.tv_usec as u64 / 1000;
    ms(usage.ru_utime) + ms(usage.ru_stime)
}

#[no_mangle]
pub extern "C" fn mana_rt_statistics(ctx: *mut ProcCtx, item: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if item & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    // The run queue of each scheduler, then the tasks that also run.
    let queued: Vec<u64> = (ctx.global.scheds.iter())
        .map(|s| s.counters.queued.load(Ordering::Relaxed) + s.inject.len() as u64)
        .collect();
    let active: Vec<u64> = (ctx.global.scheds.iter().zip(&queued))
        .map(|(s, queued)| queued + s.counters.running.load(Ordering::Relaxed) as u64)
        .collect();
    // BEAM adds the queues of the dirty schedulers, which do not exist here.
    let lengths = |ctx: &mut ProcCtx, lengths: &[u64], dirty: usize| {
        let mut out: Vec<Promoted> = lengths.iter().map(|&n| int(n)).collect();
        out.extend((0..dirty).map(|_| int(0)));
        shared_list(ctx, &out)
    };
    let value = match atom_bytes(item) {
        b"wall_clock" => {
            static LAST: AtomicU64 = AtomicU64::new(0);
            let ms = monotonic_epoch().elapsed().as_millis() as u64;
            since_last(ctx, ms, &LAST)
        }
        b"runtime" => {
            static LAST: AtomicU64 = AtomicU64::new(0);
            since_last(ctx, cpu_time(), &LAST)
        }
        name @ (b"reductions" | b"exact_reductions") => {
            static LAST: [AtomicU64; 2] = [AtomicU64::new(0), AtomicU64::new(0)];
            let slice = (REDUCTIONS_PER_SLICE - ctx.reductions).max(0) as u64;
            let n = total(ctx, |c| &c.reductions) + slice;
            since_last(ctx, n, &LAST[(name == b"reductions") as usize])
        }
        b"context_switches" => {
            let n = total(ctx, |c| &c.context_switches);
            pair(ctx, int(n), int(0))
        }
        b"garbage_collection" => {
            let n = total(ctx, |c| &c.collections);
            let words = total(ctx, |c| &c.words_reclaimed);
            shared_tuple(ctx, &[int(n), int(words), int(0)])
        }
        b"io" => {
            let input = int(INPUT_BYTES.load(Ordering::Relaxed));
            let input = pair(ctx, atom(b"input"), input);
            let output = int(OUTPUT_BYTES.load(Ordering::Relaxed));
            let output = pair(ctx, atom(b"output"), output);
            pair(ctx, input, output)
        }
        b"run_queue" | b"total_run_queue_lengths" | b"total_run_queue_lengths_all" => {
            int(queued.iter().sum())
        }
        b"total_active_tasks" | b"total_active_tasks_all" => int(active.iter().sum()),
        b"run_queue_lengths" => lengths(ctx, &queued, 1),
        b"run_queue_lengths_all" => lengths(ctx, &queued, 2),
        b"active_tasks" => lengths(ctx, &active, 1),
        b"active_tasks_all" => lengths(ctx, &active, 2),
        // The answer of BEAM while `system_flag` has not enabled it.
        b"scheduler_wall_time" | b"scheduler_wall_time_all" => {
            Promoted::immediate(known().undefined)
        }
        b"microstate_accounting" => {
            return raise_pair(ctx, atom_intern(b"unsupported_statistics"), item)
        }
        _ => return raise_badarg(ctx),
    };
    value.term()
}

/// The items that show the inside of the emulator of BEAM.
const UNSUPPORTED: &[&[u8]] = &[
    b"alloc_util_allocators",
    b"allocated_areas",
    b"allocator",
    b"check_io",
    b"dist",
    b"heap_sizes",
    b"info",
    b"loaded",
    b"procs",
];

fn os_version(ctx: &mut ProcCtx) -> Promoted {
    let mut name: libc::utsname = unsafe { std::mem::zeroed() };
    unsafe { libc::uname(&mut name) };
    let release = unsafe { std::ffi::CStr::from_ptr(name.release.as_ptr()) };
    let release = release.to_string_lossy();
    let mut numbers = release
        .split(|c: char| !c.is_ascii_digit())
        .map(|n| int(n.parse().unwrap_or(0)));
    let version = [(); 3].map(|_| numbers.next().unwrap_or(int(0)));
    shared_tuple(ctx, &version)
}

#[no_mangle]
pub extern "C" fn mana_rt_system_info(ctx: *mut ProcCtx, item: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if let Some((name, option)) = option_pair(item) {
        let option: &[u8] = match option & TAG_MASK {
            TAG_ATOM => atom_bytes(option),
            _ => b"",
        };
        return match (name, option) {
            (b"wordsize", b"internal" | b"external") => int(8).term(),
            (b"cpu_topology", b"defined" | b"detected" | b"used") => known().undefined,
            (b"allocator" | b"allocator_sizes", _) => {
                raise_pair(ctx, atom_intern(b"unsupported_system_info"), item)
            }
            _ => raise_badarg(ctx),
        };
    }
    if item & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    let cpus = || std::thread::available_parallelism().map_or(1, |n| n.get() as u64);
    let schedulers = ctx.global.n_scheds;
    let text = |ctx: &mut ProcCtx, s: &str| shared_byte_list(ctx, s.as_bytes());
    let undefined = Promoted::immediate(known().undefined);
    let nil = Promoted::immediate(NIL);
    let value = match atom_bytes(item) {
        b"otp_release" => text(ctx, "28"),
        b"system_version" => text(ctx, "mana\n"),
        b"version" => text(ctx, "16.4"),
        b"driver_version" => text(ctx, "3.3"),
        b"nif_version" => text(ctx, "2.17"),
        b"machine" => text(ctx, "BEAM"),
        b"system_architecture" => {
            let os = match std::env::consts::OS {
                "macos" => "apple-darwin",
                "linux" => "unknown-linux-gnu",
                os => os,
            };
            text(ctx, &format!("{}-{os}", std::env::consts::ARCH))
        }
        b"compat_rel" => int(28),
        b"wordsize" => int(8),
        b"endian" if cfg!(target_endian = "little") => atom(b"little"),
        b"endian" => atom(b"big"),
        b"emu_flavor" => atom(b"emu"),
        b"emu_type" | b"build_type" => atom(b"opt"),
        b"debug_compiled" => boolean(false),
        b"c_compiler_used" => pair(ctx, undefined, undefined),
        b"os_type" => {
            let os: &[u8] = if cfg!(target_os = "macos") {
                b"darwin"
            } else {
                b"linux"
            };
            pair(ctx, atom(b"unix"), atom(os))
        }
        b"os_version" => os_version(ctx),
        b"logical_processors" | b"logical_processors_available" | b"logical_processors_online" => {
            int(cpus())
        }
        b"cpu_topology" => undefined,
        b"cpu_quota" => atom(b"unknown"),
        b"schedulers"
        | b"schedulers_online"
        | b"dirty_cpu_schedulers"
        | b"dirty_cpu_schedulers_online" => int(schedulers as u64),
        // The defaults of BEAM. Files do not use other threads here.
        b"dirty_io_schedulers" => int(10),
        b"thread_pool_size" => int(1),
        b"scheduler_id" => int(ctx.sched_id as u64 + 1),
        b"scheduler_bind_type" => atom(b"unbound"),
        b"scheduler_bindings" => shared_tuple(ctx, &vec![atom(b"unbound"); schedulers]),
        b"threads" | b"smp_support" | b"kernel_poll" | b"eager_check_io" => boolean(true),
        b"multi_scheduling" if schedulers > 1 => atom(b"enabled"),
        b"multi_scheduling" => atom(b"disabled"),
        b"multi_scheduling_blockers" | b"normal_multi_scheduling_blockers" => nil,
        b"process_count" => {
            let procs = ctx.global.procs.read();
            int(procs.iter().filter(|p| p.is_some()).count() as u64)
        }
        b"atom_count" => int(interned_atom_count()),
        b"port_count" => int(port_count() as u64),
        b"ets_count" => int(table_count() as u64),
        // The defaults of BEAM. The runtime has no limits.
        b"process_limit" | b"atom_limit" | b"port_limit" => int(1_048_576),
        b"ets_limit" => int(8192),
        b"port_parallelism" => boolean(false),
        b"constant_pool_support" => boolean(true),
        b"heap_type" => atom(b"private"),
        b"min_heap_size" => pair(ctx, atom(b"min_heap_size"), int(MIN_HEAP_SIZE as u64)),
        b"min_bin_vheap_size" => {
            let size = int(MIN_BIN_VHEAP_SIZE as u64);
            pair(ctx, atom(b"min_bin_vheap_size"), size)
        }
        b"fullsweep_after" => pair(ctx, atom(b"fullsweep_after"), int(FULLSWEEP_AFTER as u64)),
        b"max_heap_size" => max_heap_size(ctx),
        b"garbage_collection" => {
            let sizes: [(&[u8], usize); 4] = [
                (b"max_heap_size", 0),
                (b"min_bin_vheap_size", MIN_BIN_VHEAP_SIZE),
                (b"min_heap_size", MIN_HEAP_SIZE),
                (b"fullsweep_after", FULLSWEEP_AFTER),
            ];
            let pairs = sizes.map(|(name, n)| pair(ctx, atom(name), int(n as u64)));
            shared_list(ctx, &pairs)
        }
        b"message_queue_data" => atom(b"on_heap"),
        // The clock of the runtime starts at 0.
        b"start_time" => int(0),
        b"end_time" => {
            // The last nanosecond in 63 bits.
            let end = make_int_mag(ctx, false, &[i64::MAX as u64]);
            return end;
        }
        b"os_monotonic_time_source" => {
            let resolution = pair(ctx, atom(b"resolution"), int(1_000_000_000));
            shared_list(ctx, &[resolution])
        }
        b"os_system_time_source" => {
            let resolution = pair(ctx, atom(b"resolution"), int(1_000_000));
            shared_list(ctx, &[resolution])
        }
        b"time_correction" => boolean(true),
        // The system time follows the clock of the OS.
        b"time_offset" => atom(b"volatile"),
        b"time_warp_mode" => atom(b"multi_time_warp"),
        b"tolerant_timeofday" => atom(b"disabled"),
        b"creation" | b"trace_control_word" => int(0),
        b"delayed_node_table_gc" => int(60),
        b"dist_buf_busy_limit" => int(1_048_576),
        b"outstanding_system_requests_limit" => int(16),
        b"dist_ctrl" | b"taints" => nil,
        b"async_dist" | b"dynamic_trace_probes" => boolean(false),
        b"dynamic_trace" => atom(b"none"),
        b"modified_timing_level" => undefined,
        b"sequential_tracer" => pair(ctx, atom(b"sequential_tracer"), boolean(false)),
        name if UNSUPPORTED.contains(&name) => {
            return raise_pair(ctx, atom_intern(b"unsupported_system_info"), item)
        }
        _ => return raise_badarg(ctx),
    };
    value.term()
}
