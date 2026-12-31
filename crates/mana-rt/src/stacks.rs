//! The stacks of processes. A scheduler keeps the stacks of its dead processes
//! for new ones, because a new mapping costs more than the rest of a spawn.

use super::*;

use corosensei::stack::Stack;

/// The most free stacks that a scheduler keeps.
const MAX_FREE: usize = 256;

/// The most memory that a free stack keeps, from its top.
const KEPT_BYTES: usize = 64 * 1024;

#[derive(Default)]
pub(crate) struct FreeStacks(Vec<DefaultStack>);

impl FreeStacks {
    pub(crate) fn take(&mut self) -> DefaultStack {
        self.0.pop().unwrap_or_else(|| new_stack(STACK_BYTES))
    }

    /// The coroutine must be done. Nothing may point into its stack.
    pub(crate) fn give(&mut self, coro: ProcCoro) {
        let stack = coro.into_stack();
        if self.0.len() < MAX_FREE && shrink(&stack) {
            self.0.push(stack);
        }
    }
}

pub(crate) fn new_stack(bytes: usize) -> DefaultStack {
    DefaultStack::new(bytes).expect("stack allocation failed")
}

/// Gives the memory below the first `KEPT_BYTES` back to the system. Drop the
/// stack if this returns false.
fn shrink(stack: &DefaultStack) -> bool {
    let bottom = stack.limit().get() + page_bytes();
    let kept = stack.base().get() - KEPT_BYTES;
    release(bottom, kept)
}

#[cfg(not(target_os = "macos"))]
fn release(bottom: usize, end: usize) -> bool {
    unsafe { libc::madvise(bottom as *mut _, end - bottom, libc::MADV_DONTNEED) == 0 }
}

/// The time of `madvise` grows with the range here, also if the range was never
/// used. And pages with the advice `MADV_FREE_REUSABLE` still look used to
/// `mincore`. So this finds the used part and maps new pages over it.
#[cfg(target_os = "macos")]
fn release(bottom: usize, end: usize) -> bool {
    let mut used = 0;
    while used < end - bottom && is_used(end - used - page_bytes()) {
        used = (2 * used).clamp(KEPT_BYTES, end - bottom);
    }
    if used == 0 {
        return true;
    }
    let access = libc::PROT_READ | libc::PROT_WRITE;
    let flags = libc::MAP_ANON | libc::MAP_PRIVATE | libc::MAP_FIXED;
    let start = (end - used) as *mut _;
    unsafe { libc::mmap(start, used, access, flags, -1, 0) != libc::MAP_FAILED }
}

/// Whether the process touched the page. The system can have compressed it.
#[cfg(target_os = "macos")]
fn is_used(page: usize) -> bool {
    const MINCORE_PAGED_OUT: libc::c_int = 0x20;
    let mut state: libc::c_char = 0;
    let found = unsafe { libc::mincore(page as *const _, 1, &mut state) } == 0;
    let used = libc::MINCORE_INCORE | MINCORE_PAGED_OUT;
    found && libc::c_int::from(state) & used != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_free_stack_keeps_only_its_top() {
        install_overflow_handler();
        for bytes in [
            8,
            KEPT_BYTES,
            KEPT_BYTES + 8,
            1 << 20,
            100 << 20,
            STACK_BYTES,
        ] {
            let stack = new_stack(STACK_BYTES);
            let words = stack.base().get() as *mut u64;
            let word = |i: usize| unsafe { words.sub(1 + i) };
            let step = page_bytes() / 8;
            for i in (0..bytes / 8).step_by(step) {
                unsafe { *word(i) = 1 };
            }
            assert!(shrink(&stack));
            for i in (0..bytes / 8).step_by(step) {
                let kept = i < KEPT_BYTES / 8;
                assert_eq!(
                    unsafe { *word(i) },
                    kept as u64,
                    "word {i} of {bytes} bytes"
                );
            }
        }
    }
}
