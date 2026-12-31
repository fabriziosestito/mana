//! Ports: `open_port/2` with an external program or with the driver
//! `ram_file_drv`. A port is the term `{mana_port, N}`.
//!
//! Two threads for each program do the blocking work. They cannot reach a process,
//! so they queue events, and a scheduler turns the events into messages. A
//! reader waits while too much of its output is in the queue.

use super::*;
use std::io::{Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::sync::mpsc::Sender;

struct Port {
    name: Vec<u8>,
    owner: usize,
    links: Vec<usize>,
    /// The references of the monitors, and the processes that own them.
    monitors: Vec<(u64, usize)>,
    binary: bool,
    input: u64,
    output: u64,
    device: Device,
}

enum Device {
    Program(Program),
    RamFile(RamFile),
}

struct Program {
    os_pid: Option<u32>,
    /// The input of the program. None if the port only reads.
    stdin: Option<Sender<Vec<u8>>>,
    queued: OpenQueue,
    /// The drop stops the reader thread.
    _cancel: UnixStream,
}

impl Port {
    fn new(ctx: &ProcCtx, name: Vec<u8>, binary: bool, device: Device) -> Port {
        cur_proc(ctx).has_ports.store(true, Ordering::Release);
        Port {
            name,
            owner: ctx.current,
            links: vec![ctx.current],
            monitors: Vec::new(),
            binary,
            input: 0,
            output: 0,
            device,
        }
    }
}

enum Event {
    Data(Vec<u8>),
    /// A part of a line, and whether the line ends there.
    Line(bool, Vec<u8>),
    Eof,
    /// The status, and the start of a line that never ended. `System.cmd` looks
    /// for this rest only once, so both messages arrive together.
    ExitStatus(i32, Vec<u8>),
    Closed(&'static [u8]),
}

static PORTS: Mutex<Handles<Port>> = Mutex::new(Handles::new());

struct Queued {
    port: usize,
    cost: usize,
    event: Event,
}

static EVENTS: SegQueue<Queued> = SegQueue::new();

/// The schedulers know of the events in the queue. Who clears it must look at
/// the queue next.
static ANNOUNCED: AtomicBool = AtomicBool::new(false);

/// The bytes that one port can have in the queue.
const PORT_QUEUE_LIMIT: usize = 256 * 1024;

/// The bytes that a scheduler delivers before it runs a process again.
const DELIVERY_LIMIT: usize = 256 * 1024;

const EVENT_COST: usize = 1024;

fn queue_event(port: usize, cost: usize, event: Event, notifier: Notifier) {
    EVENTS.push(Queued { port, cost, event });
    if !ANNOUNCED.swap(true, Ordering::SeqCst) {
        notifier.wake_all();
    }
}

/// The bytes that a port has in `EVENTS`, or None after it closed.
struct PortQueue {
    bytes: Mutex<Option<usize>>,
    changed: Condvar,
}

impl PortQueue {
    /// Waits until the queue has room. Returns false if the port is closed.
    fn reserve(&self, cost: usize) -> bool {
        let mut bytes = self.bytes.lock();
        loop {
            match &mut *bytes {
                None => return false,
                Some(n) if *n < PORT_QUEUE_LIMIT => {
                    *n += cost;
                    return true;
                }
                Some(_) => self.changed.wait(&mut bytes),
            }
        }
    }

    fn release(&self, cost: usize) {
        if let Some(n) = &mut *self.bytes.lock() {
            *n -= cost;
        }
        self.changed.notify_one();
    }
}

/// The drop lets a waiting reader end.
struct OpenQueue(std::sync::Arc<PortQueue>);

impl Drop for OpenQueue {
    fn drop(&mut self) {
        *self.0.bytes.lock() = None;
        self.0.changed.notify_one();
    }
}

const PORT_TAG: &[u8] = b"mana_port";

/// The number of the port, open or closed.
pub(crate) fn port_id(t: u64) -> Option<usize> {
    match option_pair(t)? {
        (PORT_TAG, id) if id & TAG_MASK == TAG_SMALL => usize::try_from(id as i64 >> 3).ok(),
        _ => None,
    }
}

fn port_term(ctx: &mut ProcCtx, id: usize) -> u64 {
    pair_term(ctx, PORT_TAG, small(id as i64))
}

fn shared_port(ctx: &mut ProcCtx, id: usize) -> Promoted {
    let fields = [atom_intern(PORT_TAG), small(id as i64)];
    shared_tuple(ctx, &fields.map(Promoted::immediate))
}

fn small(v: i64) -> u64 {
    ((v << 3) as u64) | TAG_SMALL
}

fn shared_pair(ctx: &mut ProcCtx, tag: &[u8], value: Promoted) -> Promoted {
    shared_tuple(ctx, &[Promoted::immediate(atom_intern(tag)), value])
}

fn raise_reason(ctx: &mut ProcCtx, reason: u64) -> u64 {
    ctx.exc_class = atom_intern(b"error");
    ctx.exc_reason = reason;
    EXC_SENTINEL
}

/// A string that crosses the system interface: a binary or a charlist.
fn os_text(ctx: &ProcCtx, t: u64) -> Option<std::ffi::OsString> {
    let bytes = match bin_parts(t) {
        Some(_) => bin_bytes(ctx, t).to_vec(),
        None => env_text(t)?,
    };
    (!bytes.contains(&0)).then(|| std::ffi::OsString::from_vec(bytes))
}

#[derive(Default)]
struct Options {
    args: Option<Vec<std::ffi::OsString>>,
    arg0: Option<std::ffi::OsString>,
    cd: Option<std::ffi::OsString>,
    /// None removes the variable.
    env: Vec<(Vec<u8>, Option<Vec<u8>>)>,
    line: Option<usize>,
    binary: bool,
    stderr_to_stdout: bool,
    exit_status: bool,
    eof: bool,
    only_in: bool,
    only_out: bool,
}

enum BadOption {
    Invalid,
    /// BEAM has the option and this runtime does not.
    Unsupported(u64),
}

impl Options {
    fn parse(ctx: &ProcCtx, list: u64) -> Result<Options, BadOption> {
        let mut o = Options::default();
        for option in list_elems(list).ok_or(BadOption::Invalid)? {
            if option & TAG_MASK == TAG_ATOM {
                o.flag(option)?;
            } else {
                let (name, value) = option_pair(option).ok_or(BadOption::Invalid)?;
                o.pair(ctx, option, name, value)?;
            }
        }
        Ok(o)
    }

    fn flag(&mut self, option: u64) -> Result<(), BadOption> {
        match atom_bytes(option) {
            b"binary" => self.binary = true,
            b"stderr_to_stdout" => self.stderr_to_stdout = true,
            b"exit_status" => self.exit_status = true,
            b"eof" => self.eof = true,
            b"in" => self.only_in = true,
            b"out" => self.only_out = true,
            b"stream" => self.line = None,
            // These change nothing on Unix.
            b"use_stdio" | b"hide" | b"overlapped_io" => {}
            b"nouse_stdio" => return Err(BadOption::Unsupported(option)),
            _ => return Err(BadOption::Invalid),
        }
        Ok(())
    }

    fn pair(
        &mut self,
        ctx: &ProcCtx,
        option: u64,
        name: &[u8],
        value: u64,
    ) -> Result<(), BadOption> {
        let text = |t| os_text(ctx, t).ok_or(BadOption::Invalid);
        match name {
            b"args" => {
                let args = list_elems(value).ok_or(BadOption::Invalid)?;
                self.args = Some(args.into_iter().map(text).collect::<Result<_, _>>()?);
            }
            b"arg0" => self.arg0 = Some(text(value)?),
            b"cd" => self.cd = Some(text(value)?),
            b"env" => {
                for variable in list_elems(value).ok_or(BadOption::Invalid)? {
                    let &[name, value] = tuple_elems(variable).ok_or(BadOption::Invalid)? else {
                        return Err(BadOption::Invalid);
                    };
                    let name = env_text(name).ok_or(BadOption::Invalid)?;
                    let value = if value == known().false_a {
                        None
                    } else {
                        Some(env_text(value).ok_or(BadOption::Invalid)?)
                    };
                    self.env.push((name, value));
                }
            }
            b"line" if value & TAG_MASK == TAG_SMALL && value as i64 >> 3 > 0 => {
                self.line = Some((value as i64 >> 3) as usize);
            }
            // A hint to the scheduler of BEAM.
            b"parallelism" if value == known().true_a || value == known().false_a => {}
            b"packet" if [1, 2, 4].map(small).contains(&value) => {
                return Err(BadOption::Unsupported(option))
            }
            b"busy_limits_port" | b"busy_limits_msgq" => {
                return Err(BadOption::Unsupported(option))
            }
            _ => return Err(BadOption::Invalid),
        }
        Ok(())
    }

    fn command(&self, program: &std::ffi::OsStr) -> Command {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let mut command = Command::new(program);
        command.args(self.args.iter().flatten());
        if let Some(arg0) = &self.arg0 {
            command.arg0(arg0);
        }
        if let Some(cd) = &self.cd {
            command.current_dir(cd);
        }
        let mut env = os_env().clone();
        for (name, value) in &self.env {
            match value {
                Some(value) => env.insert(name.clone(), value.clone()),
                None => env.remove(name),
            };
        }
        command.env_clear();
        command.envs(
            env.iter()
                .map(|(k, v)| (OsStr::from_bytes(k), OsStr::from_bytes(v))),
        );
        command
    }
}

fn spawn(o: &Options, mut command: Command) -> std::io::Result<(Child, Option<ChildStdout>)> {
    let reads = !o.only_out || o.only_in;
    let writes = !o.only_in || o.only_out;
    if writes {
        command.stdin(Stdio::piped());
    }
    if reads {
        command.stdout(Stdio::piped());
    }
    if o.stderr_to_stdout {
        // Runs in the child, after its stdout is in place.
        unsafe {
            command.pre_exec(|| match libc::dup2(1, 2) {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
    }
    let mut child = command.spawn()?;
    let out = child.stdout.take();
    Ok((child, out))
}

/// The program and the name of the port.
fn port_program(
    ctx: &ProcCtx,
    name: u64,
    o: &mut Options,
) -> Option<(std::ffi::OsString, Vec<u8>)> {
    let (kind, value) = option_pair(name)?;
    let text = os_text(ctx, value)?;
    let name = text.clone().into_vec();
    match kind {
        b"spawn_executable" => Some((text, name)),
        b"spawn" if o.args.is_none() && o.arg0.is_none() => {
            let mut script = std::ffi::OsString::from("exec ");
            script.push(&text);
            o.args = Some(vec!["-c".into(), script]);
            Some(("/bin/sh".into(), name))
        }
        _ => None,
    }
}

/// The other drivers in the emulator. Each other name of a `spawn` is a command
/// of the shell.
const UNSUPPORTED_DRIVERS: &[&[u8]] = &[b"tcp_inet", b"udp_inet", b"sctp_inet"];

/// The first word of a `{spawn, Name}`, which can name a driver.
fn driver_name(ctx: &ProcCtx, name: u64) -> Option<Vec<u8>> {
    let (b"spawn", value) = option_pair(name)? else {
        return None;
    };
    let text = os_text(ctx, value)?.into_vec();
    text.split(|&b| b == b' ').next().map(<[u8]>::to_vec)
}

#[no_mangle]
pub extern "C" fn mana_rt_open_port(ctx: *mut ProcCtx, name: u64, options: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let mut o = match Options::parse(ctx, options) {
        Ok(o) => o,
        Err(BadOption::Invalid) => return raise_badarg(ctx),
        Err(BadOption::Unsupported(option)) => {
            return raise_pair(ctx, atom_intern(b"unsupported_port_option"), option)
        }
    };
    if matches!(option_pair(name), Some((b"fd", _))) {
        return raise_pair(ctx, atom_intern(b"unsupported_port"), name);
    }
    let driver = driver_name(ctx, name).unwrap_or_default();
    if driver == b"ram_file_drv" {
        let port = Port::new(ctx, driver, o.binary, Device::RamFile(RamFile::default()));
        let id = PORTS.lock().insert(port);
        return port_term(ctx, id);
    }
    if UNSUPPORTED_DRIVERS.contains(&&driver[..]) {
        return raise_pair(ctx, atom_intern(b"unsupported_port"), name);
    }
    let Some((program, name)) = port_program(ctx, name, &mut o) else {
        return raise_badarg(ctx);
    };
    if let Err(e) = check_executable(&program) {
        return raise_reason(ctx, posix_atom(&e));
    }
    let Ok((cancel, cancelled)) = UnixStream::pair() else {
        return raise_reason(ctx, atom_intern(b"emfile"));
    };
    let queued = std::sync::Arc::new(PortQueue {
        bytes: Mutex::new(Some(0)),
        changed: Condvar::new(),
    });
    let mut reader = Reader {
        port: 0,
        queued: queued.clone(),
        line: o.line,
        buffer: Vec::new(),
        eof: o.eof,
        exit_status: o.exit_status,
        reads: !o.only_out || o.only_in,
        cancelled,
        notifier: Notifier::new(ctx.global),
    };
    let (child, out) = match spawn(&o, o.command(&program)) {
        Ok((child, out)) => (Ok(child), out),
        // On BEAM the child fails, and its status is the error.
        Err(e) => {
            if let Some(cd) = o.cd.as_ref().filter(|cd| std::fs::read_dir(cd).is_err()) {
                eprintln!("spawn: Could not cd to {}", cd.to_string_lossy());
            }
            (Err(e.raw_os_error().unwrap_or(1)), None)
        }
    };
    let (mut child, os_pid) = match child {
        Ok(child) => {
            let os_pid = child.id();
            (Ok(child), Some(os_pid))
        }
        Err(status) => (Err(status), None),
    };
    let stdin = child.as_mut().ok().and_then(|child| child.stdin.take());
    let writes = !o.only_in || o.only_out;
    let (sender, chunks) = std::sync::mpsc::channel::<Vec<u8>>();
    let program = Program {
        os_pid,
        stdin: writes.then_some(sender),
        queued: OpenQueue(queued),
        _cancel: cancel,
    };
    let port = Port::new(ctx, name, o.binary, Device::Program(program));
    let id = PORTS.lock().insert(port);
    reader.port = id;
    let notifier = reader.notifier;
    let started = std::thread::Builder::new()
        .name("mana-port-in".into())
        .spawn(move || reader.run(child, out))
        .and_then(|_| {
            let Some(stdin) = stdin else {
                return Ok(());
            };
            std::thread::Builder::new()
                .name("mana-port-out".into())
                .spawn(move || write_chunks(id, stdin, chunks, notifier))
                .map(|_| ())
        });
    if started.is_err() {
        PORTS.lock().remove(id);
        return raise_reason(ctx, atom_intern(b"system_limit"));
    }
    port_term(ctx, id)
}

fn check_executable(program: &std::ffi::OsStr) -> std::io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    std::fs::metadata(program)?;
    let path = std::ffi::CString::new(program.as_bytes())?;
    match unsafe { libc::access(path.as_ptr(), libc::X_OK) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

fn write_chunks(
    port: usize,
    mut stdin: std::process::ChildStdin,
    chunks: std::sync::mpsc::Receiver<Vec<u8>>,
    notifier: Notifier,
) {
    // A write to a program that closed its input is an error, not a signal.
    // macOS sends the signal to the process, not to the thread.
    #[cfg(target_os = "macos")]
    unsafe {
        const F_SETNOSIGPIPE: libc::c_int = 73;
        libc::fcntl(stdin.as_raw_fd(), F_SETNOSIGPIPE, 1);
    }
    #[cfg(not(target_os = "macos"))]
    unsafe {
        let mut set: libc::sigset_t = std::mem::zeroed();
        libc::sigemptyset(&mut set);
        libc::sigaddset(&mut set, libc::SIGPIPE);
        libc::pthread_sigmask(libc::SIG_BLOCK, &set, std::ptr::null_mut());
    }
    for chunk in chunks {
        if stdin.write_all(&chunk).is_err() {
            return queue_event(port, 0, Event::Closed(b"epipe"), notifier);
        }
    }
}

struct Reader {
    port: usize,
    queued: std::sync::Arc<PortQueue>,
    line: Option<usize>,
    /// The start of a line.
    buffer: Vec<u8>,
    eof: bool,
    exit_status: bool,
    reads: bool,
    cancelled: UnixStream,
    notifier: Notifier,
}

impl Reader {
    fn push(&self, event: Event) {
        let bytes = match &event {
            Event::Data(bytes) | Event::Line(_, bytes) => bytes.len(),
            _ => 0,
        };
        let cost = EVENT_COST + bytes;
        if self.queued.reserve(cost) {
            queue_event(self.port, cost, event, self.notifier);
        }
    }

    fn run(mut self, child: Result<Child, i32>, out: Option<ChildStdout>) {
        let at_end = match out {
            Some(out) => self.read_all(out),
            None => self.reads,
        };
        // Also for a closed port: a child that nobody waits for is a zombie.
        let wait = move || match child {
            Ok(mut child) => child.wait().map_or(1, |status| {
                let signal = || 128 + status.signal().unwrap_or(0);
                status.code().unwrap_or_else(signal)
            }),
            Err(status) => status,
        };
        if !at_end {
            wait();
            return;
        }
        // The order of BEAM: the status, the rest of a line, the end.
        let mut wait = Some(wait);
        if self.exit_status {
            let status = wait.take().map_or(1, |wait| wait());
            let rest = std::mem::take(&mut self.buffer);
            self.push(Event::ExitStatus(status, rest));
        } else if !self.buffer.is_empty() {
            let rest = std::mem::take(&mut self.buffer);
            self.push(Event::Line(false, rest));
        }
        self.push(if self.eof {
            Event::Eof
        } else {
            Event::Closed(b"normal")
        });
        if let Some(wait) = wait {
            wait();
        }
    }

    /// Returns false if the port was closed first.
    fn read_all(&mut self, mut out: ChildStdout) -> bool {
        let mut chunk = vec![0u8; 64 * 1024];
        loop {
            let mut fds = [out.as_raw_fd(), self.cancelled.as_raw_fd()].map(|fd| libc::pollfd {
                fd,
                events: libc::POLLIN,
                revents: 0,
            });
            unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) };
            if fds[1].revents != 0 {
                return false;
            }
            if fds[0].revents == 0 {
                continue;
            }
            match out.read(&mut chunk) {
                Ok(0) => return true,
                Ok(n) => self.data(&chunk[..n]),
                Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return true,
            }
        }
    }

    fn data(&mut self, bytes: &[u8]) {
        let Some(max) = self.line else {
            return self.push(Event::Data(bytes.to_vec()));
        };
        for &byte in bytes {
            if byte == b'\n' {
                let line = std::mem::take(&mut self.buffer);
                self.push(Event::Line(true, line));
                continue;
            }
            if self.buffer.len() == max {
                let part = std::mem::take(&mut self.buffer);
                self.push(Event::Line(false, part));
            }
            self.buffer.push(byte);
        }
    }
}

pub(crate) fn drain_port_events(ctx: &mut ProcCtx) {
    // Two schedulers must not reorder the messages of one port.
    static ORDER: Mutex<()> = Mutex::new(());
    if ANNOUNCED.load(Ordering::SeqCst) {
        ANNOUNCED.store(false, Ordering::SeqCst);
    }
    while !EVENTS.is_empty() {
        // The holder looks at the queue again after it unlocks.
        std::sync::atomic::fence(Ordering::SeqCst);
        let Some(order) = ORDER.try_lock() else {
            return;
        };
        let mut delivered = 0;
        while let Some(queued) = EVENTS.pop() {
            port_event(ctx, queued.port, queued.cost, queued.event);
            delivered += queued.cost;
            if delivered >= DELIVERY_LIMIT {
                // Do not sleep on the rest.
                wake_sched(ctx.global, ctx.sched_id);
                return;
            }
        }
        drop(order);
        std::sync::atomic::fence(Ordering::SeqCst);
    }
}

fn port_event(ctx: &mut ProcCtx, id: usize, cost: usize, event: Event) {
    let (owner, binary) = {
        let mut ports = PORTS.lock();
        let Some(port) = ports.get_mut(id) else {
            return;
        };
        if let Event::Data(bytes) | Event::Line(_, bytes) | Event::ExitStatus(_, bytes) = &event {
            port.input += bytes.len() as u64;
            INPUT_BYTES.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        }
        if let Device::Program(program) = &port.device {
            program.queued.0.release(cost);
        }
        (port.owner, port.binary)
    };
    let data = |ctx: &mut ProcCtx, bytes: &[u8]| match binary {
        true => shared_bin(ctx, bytes),
        false => shared_byte_list(ctx, bytes),
    };
    let line = |ctx: &mut ProcCtx, ends: bool, bytes: &[u8]| {
        let bytes = data(ctx, bytes);
        let line = shared_pair(ctx, if ends { b"eol" } else { b"noeol" }, bytes);
        shared_pair(ctx, b"data", line)
    };
    let message = match event {
        Event::Data(bytes) => {
            let bytes = data(ctx, &bytes);
            shared_pair(ctx, b"data", bytes)
        }
        Event::Line(ends, bytes) => line(ctx, ends, &bytes),
        Event::ExitStatus(status, rest) => {
            let status = Promoted::immediate(small(status as i64));
            let status = shared_pair(ctx, b"exit_status", status);
            if rest.is_empty() {
                status
            } else {
                let rest = line(ctx, false, &rest);
                let port = shared_port(ctx, id);
                let messages = [status, rest].map(|m| shared_tuple(ctx, &[port, m]));
                return push_all_and_wake(ctx, owner, &messages);
            }
        }
        Event::Eof => Promoted::immediate(atom_intern(b"eof")),
        Event::Closed(reason) => {
            let reason = Promoted::immediate(atom_intern(reason));
            close_port(ctx, id, reason);
            return;
        }
    };
    send_from_port(ctx, id, owner, message);
}

fn send_from_port(ctx: &mut ProcCtx, id: usize, to: usize, message: Promoted) {
    let port = shared_port(ctx, id);
    let message = shared_tuple(ctx, &[port, message]);
    push_and_wake(ctx, to, message);
}

/// Returns false if the port was not open.
fn close_port(ctx: &mut ProcCtx, id: usize, reason: Promoted) -> bool {
    let object = shared_port(ctx, id);
    let links = {
        let mut ports = PORTS.lock();
        let Some(port) = ports.remove(id) else {
            return false;
        };
        // Under the lock: no 'DOWN' message after `demonitor` returns.
        for (monitor, pid) in port.monitors {
            push_port_down(ctx, monitor, pid, object, reason);
        }
        port.links
    };
    for pid in links {
        port_exit_signal(ctx, object, pid, reason);
    }
    true
}

fn push_port_down(ctx: &mut ProcCtx, monitor: u64, pid: usize, object: Promoted, reason: Promoted) {
    let [tag, monitor, kind] =
        [known().down_up, monitor, atom_intern(b"port")].map(Promoted::immediate);
    let message = shared_tuple(ctx, &[tag, monitor, kind, object, reason]);
    push_and_wake(ctx, pid, message);
}

/// Closes the ports of a dead process.
pub(crate) fn port_owner_died(ctx: &mut ProcCtx, pid: usize, reason: Promoted) {
    let mut owned = Vec::new();
    for (id, port) in PORTS.lock().iter_mut() {
        port.links.retain(|&linked| linked != pid);
        port.monitors.retain(|&(_, watcher)| watcher != pid);
        if port.owner == pid {
            owned.push(id);
        }
    }
    for id in owned {
        close_port(ctx, id, reason);
    }
}

fn shared_ports(ctx: &mut ProcCtx, has: impl Fn(&Port) -> bool) -> Vec<Promoted> {
    let ids: Vec<usize> = {
        let ports = PORTS.lock();
        ports
            .iter()
            .filter(|(_, p)| has(p))
            .map(|(id, _)| id)
            .collect()
    };
    ids.into_iter().map(|id| shared_port(ctx, id)).collect()
}

pub(crate) fn ports_linked_to(ctx: &mut ProcCtx, pid: usize) -> Vec<Promoted> {
    shared_ports(ctx, |port| port.links.contains(&pid))
}

pub(crate) fn ports_monitored_by(ctx: &mut ProcCtx, pid: usize) -> Vec<Promoted> {
    shared_ports(ctx, |port| port.monitors.iter().any(|&(_, p)| p == pid))
}

/// Runs `f` on an open port.
fn with_port<T>(t: u64, f: impl FnOnce(&mut Port) -> T) -> Option<T> {
    PORTS.lock().get_mut(port_id(t)?).map(f)
}

#[no_mangle]
pub extern "C" fn mana_rt_is_port(_: *mut ProcCtx, t: u64) -> u64 {
    if port_id(t).is_some() {
        known().true_a
    } else {
        known().false_a
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_port_close(ctx: *mut ProcCtx, port: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let normal = Promoted::immediate(known().normal);
    match port_id(port) {
        Some(id) if close_port(ctx, id, normal) => known().true_a,
        _ => raise_badarg(ctx),
    }
}

#[no_mangle]
pub extern "C" fn mana_rt_port_command(ctx: *mut ProcCtx, port: u64, data: u64) -> u64 {
    mana_rt_port_command3(ctx, port, data, NIL)
}

#[no_mangle]
pub extern "C" fn mana_rt_port_command3(
    ctx: *mut ProcCtx,
    port: u64,
    data: u64,
    options: u64,
) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let force = atom_intern(b"force");
    // A command never suspends the caller.
    let no_suspend = atom_intern(b"nosuspend");
    let Some(options) = list_elems(options) else {
        return raise_badarg(ctx);
    };
    if options.iter().any(|&o| o != force && o != no_suspend) {
        return raise_badarg(ctx);
    }
    if options.contains(&force) {
        return raise_reason(ctx, atom_intern(b"notsup"));
    }
    let mut bytes = Vec::new();
    if iolist_flatten(data, &mut bytes).is_err() || !write_port(ctx, port, bytes) {
        return raise_badarg(ctx);
    }
    known().true_a
}

/// Returns false if the port is not open.
fn write_port(ctx: &mut ProcCtx, port: u64, bytes: Vec<u8>) -> bool {
    let mut reply = None;
    let written = with_port(port, |port| {
        port.output += bytes.len() as u64;
        OUTPUT_BYTES.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        match &mut port.device {
            // An error of the writer thread closes the port.
            Device::Program(program) => {
                let stdin = program.stdin.as_ref();
                stdin.map(|stdin| stdin.send(bytes)).is_some()
            }
            Device::RamFile(file) => {
                if let Some(answer) = file.command(&bytes) {
                    port.input += answer.size() as u64;
                    INPUT_BYTES.fetch_add(answer.size() as u64, Ordering::Relaxed);
                    reply = Some((port.owner, port.binary, answer));
                }
                true
            }
        }
    });
    if let (Some((owner, binary, reply)), Some(id)) = (reply, port_id(port)) {
        let data = reply.promote(ctx, binary);
        let message = shared_pair(ctx, b"data", data);
        send_from_port(ctx, id, owner, message);
    }
    if let (Some(false), Some(id)) = (written, port_id(port)) {
        close_port(ctx, id, Promoted::immediate(atom_intern(b"ebadf")));
    }
    written.is_some()
}

/// Sets the owner. The old owner stays linked.
fn connect(ctx: &mut ProcCtx, port: u64, pid: usize) -> bool {
    let Some(cell) = proc_ref(ctx.global, pid) else {
        return false;
    };
    let p = unsafe { &*cell.0.get() };
    p.has_ports.store(true, Ordering::Release);
    with_port(port, |port| {
        let open = is_open(ctx.global, pid);
        if open {
            port.owner = pid;
            if !port.links.contains(&pid) {
                port.links.push(pid);
            }
        }
        open
    })
    .unwrap_or(false)
}

#[no_mangle]
pub extern "C" fn mana_rt_port_connect(ctx: *mut ProcCtx, port: u64, pid: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    match pid_id(pid) {
        Some(pid) if connect(ctx, port, pid) => known().true_a,
        _ => raise_badarg(ctx),
    }
}

/// `Port ! Message`. A message that is not a command of the owner is a
/// `badsig`.
pub(crate) fn port_message(ctx: &mut ProcCtx, port: u64, message: u64) {
    let Some((id, owner)) = port_id(port).zip(with_port(port, |port| port.owner)) else {
        return;
    };
    let command = match tuple_elems(message) {
        Some(&[from, command]) if pid_id(from) == Some(owner) => command,
        _ => 0,
    };
    let reply = |ctx: &mut ProcCtx, reply: &[u8]| {
        let reply = Promoted::immediate(atom_intern(reply));
        send_from_port(ctx, id, owner, reply);
    };
    if command == atom_intern(b"close") {
        close_port(ctx, id, Promoted::immediate(known().normal));
        return reply(ctx, b"closed");
    }
    let done = match option_pair(command) {
        Some((b"command", data)) => {
            let mut bytes = Vec::new();
            iolist_flatten(data, &mut bytes).is_ok() && write_port(ctx, port, bytes)
        }
        Some((b"connect", pid)) => {
            let done = pid_id(pid).is_some_and(|pid| connect(ctx, port, pid));
            if done {
                reply(ctx, b"connected");
            }
            done
        }
        _ => false,
    };
    if !done {
        close_port(ctx, id, Promoted::immediate(atom_intern(b"badsig")));
    }
}

/// `exit(Port, Reason)`
pub(crate) fn exit_port(ctx: &mut ProcCtx, port: u64, reason: Promoted) {
    let reason = if reason.term() == known().kill {
        Promoted::immediate(known().killed)
    } else {
        reason
    };
    if let Some(id) = port_id(port) {
        close_port(ctx, id, reason);
    }
}

pub(crate) fn link_port(ctx: &mut ProcCtx, port: u64) {
    let me = ctx.current;
    cur_proc(ctx).has_ports.store(true, Ordering::Release);
    let linked = with_port(port, |port| {
        if !port.links.contains(&me) {
            port.links.push(me);
        }
    });
    if let (None, Some(id)) = (linked, port_id(port)) {
        let object = shared_port(ctx, id);
        port_exit_signal(ctx, object, me, Promoted::immediate(known().noproc));
    }
}

pub(crate) fn unlink_port(ctx: &mut ProcCtx, port: u64) {
    let me = ctx.current;
    with_port(port, |port| port.links.retain(|&pid| pid != me));
}

pub(crate) fn monitor_port(ctx: &mut ProcCtx, port: u64) -> u64 {
    let me = ctx.current;
    cur_proc(ctx).has_ports.store(true, Ordering::Release);
    let monitor = make_ref_term();
    let monitored = with_port(port, |port| port.monitors.push((monitor, me)));
    if let (None, Some(id)) = (monitored, port_id(port)) {
        let object = shared_port(ctx, id);
        push_port_down(
            ctx,
            monitor,
            me,
            object,
            Promoted::immediate(known().noproc),
        );
    }
    monitor
}

pub(crate) fn port_count() -> usize {
    PORTS.lock().iter().count()
}

/// Returns whether the monitor was active.
pub(crate) fn demonitor_port(monitor: u64) -> bool {
    let mut active = false;
    for (_, port) in PORTS.lock().iter_mut() {
        let monitors = port.monitors.len();
        port.monitors.retain(|&(m, _)| m != monitor);
        active |= port.monitors.len() != monitors;
    }
    active
}

#[no_mangle]
pub extern "C" fn mana_rt_ports(ctx: *mut ProcCtx) -> u64 {
    let ctx = unsafe { &mut *ctx };
    let ids: Vec<usize> = PORTS.lock().iter().map(|(id, _)| id).collect();
    let mut roots = Roots::new(ctx);
    let list = roots.push(NIL);
    for id in ids.into_iter().rev() {
        let port = port_term(roots.ctx, id);
        roots.prepend(list, port);
    }
    roots.get(list)
}

/// The order of `port_info/1`.
const INFO_ITEMS: [&[u8]; 7] = [
    b"name",
    b"links",
    b"id",
    b"connected",
    b"input",
    b"output",
    b"os_pid",
];

/// The pair of an item, or None if the port is not open.
fn info_pair(ctx: &mut ProcCtx, port: u64, item: &[u8]) -> Option<u64> {
    enum Value {
        Term(u64),
        Text(Vec<u8>),
        Pids(Vec<usize>),
    }
    let id = port_id(port)?;
    let value = with_port(port, |port| match item {
        b"name" => Value::Text(port.name.clone()),
        b"links" => Value::Pids(port.links.clone()),
        b"connected" => Value::Term(make_pid(port.owner)),
        b"input" => Value::Term(small(port.input as i64)),
        b"output" => Value::Term(small(port.output as i64)),
        b"os_pid" => Value::Term(match &port.device {
            Device::Program(Program {
                os_pid: Some(pid), ..
            }) => small(*pid as i64),
            _ => known().undefined,
        }),
        _ => Value::Term(small(id as i64)),
    })?;
    let value = match value {
        Value::Term(t) => t,
        Value::Text(text) => os_text_to_list(ctx, &text),
        Value::Pids(pids) => {
            let mut roots = Roots::new(ctx);
            let list = roots.push(NIL);
            for pid in pids.into_iter().rev() {
                roots.prepend(list, make_pid(pid));
            }
            roots.get(list)
        }
    };
    Some(pair_term(ctx, item, value))
}

#[no_mangle]
pub extern "C" fn mana_rt_port_info(ctx: *mut ProcCtx, port: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if port_id(port).is_none() {
        return raise_badarg(ctx);
    }
    let mut roots = Roots::new(ctx);
    let port = roots.push(port);
    let list = roots.push(NIL);
    for item in INFO_ITEMS.into_iter().rev() {
        let term = roots.get(port);
        let Some(pair) = info_pair(roots.ctx, term, item) else {
            return known().undefined;
        };
        roots.prepend(list, pair);
    }
    roots.get(list)
}

#[no_mangle]
pub extern "C" fn mana_rt_port_info2(ctx: *mut ProcCtx, port: u64, item: u64) -> u64 {
    let ctx = unsafe { &mut *ctx };
    if port_id(port).is_none() || item & TAG_MASK != TAG_ATOM {
        return raise_badarg(ctx);
    }
    match atom_bytes(item) {
        // A port has no name here.
        b"registered_name" => match with_port(port, |_| ()) {
            Some(()) => NIL,
            None => known().undefined,
        },
        name if INFO_ITEMS.contains(&name) => {
            info_pair(ctx, port, name).unwrap_or(known().undefined)
        }
        b"locking" | b"memory" | b"monitors" | b"monitored_by" | b"parallelism" | b"queue_size" => {
            raise_pair(ctx, atom_intern(b"unsupported_port_info"), item)
        }
        _ => raise_badarg(ctx),
    }
}
