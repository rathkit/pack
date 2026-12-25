//! The allocator of the `rkp` program on Linux.
//!
//! A build is over in some milliseconds and asks for a hundred thousand small blocks. The general allocator is not made for that: it keeps a
//! heap for each thread, looks after every block it hands out, and each page of 4 KB is a trip into the kernel when it is first touched. Here
//! all threads cut small blocks from one region, whose pages are asked for 128 KB at a time.
//!
//! - Blocks up to `LARGEST` have one of a fixed set of sizes (`class_of`) and are the first of a list of freed ones or the next bytes of the
//!   thread's chunk. Bigger ones, and unusual alignments, go to the system's allocator, which gives their memory back: keeping those too was no
//!   faster and took more memory, three quarters more with blocks up to 1 MB.
//! - A freed block goes to the list of the thread that frees it. A list that holds `KEEP` is handed to all threads, so what one thread
//!   allocates and another frees, again and again while a server rebuilds, comes back to the first.
//! - With musl, blocks up to `MIDDLE` are cut from the region too, and freed ones are kept in one list for each size (`middle_of`). Its
//!   allocator has one lock for all threads, which eight of them spend more time waiting for than working.
//! - What a thread holds, its lists and the rest of its chunk, is handed over when it ends.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::UnsafeCell;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicUsize, Ordering};

unsafe extern "C" {
    fn mmap(addr: *mut u8, len: usize, prot: i32, flags: i32, fd: i32, offset: i64) -> *mut u8;
    fn madvise(addr: *mut u8, len: usize, advice: i32) -> i32;
}

/// Address space, not memory: a page is there once it is touched.
const REGION: usize = 64 << 30;
/// Pages are asked for this much at a time. A multiple of every page size Linux has on 64 bits.
const STEP: usize = 128 << 10;
/// What a thread takes from the region at a time.
const CHUNK: usize = 8 << 10;
const LARGEST: usize = 512;
/// Sizes go in steps of 16 bytes.
const CLASSES: usize = LARGEST / 16;
/// A list of freed blocks is handed to all threads when it holds this much.
const KEEP: usize = 4 << 10;

/// The largest block that is not left to the system: with glibc no other than the small ones. (1 MB was no faster and took up to 60% more
/// memory.)
const MIDDLE: usize = if cfg!(target_env = "musl") { 128 << 10 } else { LARGEST };
/// Four sizes from each power of two to the next, from `LARGEST` on.
const MIDDLES: usize = 32;

/// A freed block. Every block has at least 16 bytes.
struct Free {
    next: *mut Free,
    /// In the first block of a list that was handed over: the first of the list below it. In its second block: how many blocks it has.
    below: *mut Free,
}

/// What a thread has: the rest of its chunk, and its freed blocks by size.
struct Local {
    at: usize,
    end: usize,
    lists: [*mut Free; CLASSES],
    /// How many blocks each list has. `FULL` for a thread that is not `known` yet or is `gone`: its lists are empty, and the first block it
    /// frees takes the slow way.
    held: [u32; CLASSES],
    /// `LEAVING` is set up, or about to be.
    known: bool,
    /// The thread is ending and has handed over what it held. It still frees some blocks, and may ask for some.
    gone: bool,
}

const FULL: u32 = u32::MAX >> 1;

/// Lists of freed blocks of one size that any thread may take. `busy` is held for a few loads and stores.
struct Shared {
    busy: AtomicBool,
    top: AtomicPtr<Free>,
}

/// Where the region starts: 0 before it was asked for, `NONE` when the system gave none.
static START: AtomicUsize = AtomicUsize::new(0);
const NONE: usize = 1;
static NEXT: AtomicUsize = AtomicUsize::new(0);
/// The pages up to here were asked for.
static ASKED: AtomicUsize = AtomicUsize::new(0);
/// What threads that ended left of their chunks.
static RESTS: Shared = Shared { busy: AtomicBool::new(false), top: AtomicPtr::new(null_mut()) };
static OPENING: AtomicBool = AtomicBool::new(false);
static SHARED: [Shared; CLASSES] = [const { Shared { busy: AtomicBool::new(false), top: AtomicPtr::new(null_mut()) } }; CLASSES];

static MIDDLE_ONES: [Shared; MIDDLES] = [const { Shared { busy: AtomicBool::new(false), top: AtomicPtr::new(null_mut()) } }; MIDDLES];

thread_local! {
    static LOCAL: UnsafeCell<Local> = const { UnsafeCell::new(Local { at: 0, end: 0, lists: [null_mut(); CLASSES], held: [FULL; CLASSES], known: false, gone: false }) };
    /// Apart from `LOCAL`, which has nothing to drop: so using that costs no check whether it is still there.
    static LEAVING: HandOver = const { HandOver };
}

struct HandOver;

impl Drop for HandOver {
    fn drop(&mut self) {
        with_local(|local| {
            local.gone = true;
            leave_rest(local);
            (0..CLASSES).for_each(|class| hand_over(local, class));
        });
    }
}

/// `work` must not allocate or free.
#[inline(always)]
fn with_local<R>(work: impl FnOnce(&mut Local) -> R) -> R {
    // SAFETY: only this thread has it, and as `work` does not come back here, there is one reference at a time.
    LOCAL.with(|local| work(unsafe { &mut *local.get() }))
}

#[inline(always)]
fn class_of(size: usize) -> usize {
    size.saturating_sub(1) >> 4
}

#[inline(always)]
fn size_of(class: usize) -> usize {
    (class + 1) << 4
}

#[inline(always)]
fn is_small(layout: &Layout) -> bool {
    layout.size() <= LARGEST && layout.align() <= 16
}

#[inline(always)]
fn is_middle(layout: &Layout) -> bool {
    layout.size() > LARGEST && layout.size() <= MIDDLE && layout.align() <= 16
}

/// The class of a size above `LARGEST` and up to `MIDDLE`, and the size of its blocks.
#[inline(always)]
fn middle_of(size: usize) -> (usize, usize) {
    let power = (size - 1).ilog2() as usize;
    let step = (size - 1) >> (power - 2) & 3;
    ((power - LARGEST.ilog2() as usize) * 4 + step, (5 + step) << (power - 2))
}

/// A block for a middle size (null: there is none) and whether it is fresh, that is, all zero.
#[inline(never)]
fn take_middle(size: usize) -> (*mut u8, bool) {
    let (class, size) = middle_of(size);
    let shared = &MIDDLE_ONES[class];
    if !shared.top.load(Ordering::Relaxed).is_null() {
        let first = locked(&shared.busy, || {
            let first = shared.top.load(Ordering::Relaxed);
            if !first.is_null() {
                // SAFETY: a freed block; under the lock it is ours alone.
                shared.top.store(unsafe { (*first).next }, Ordering::Relaxed);
            }
            first
        });
        if !first.is_null() {
            return (first.cast(), false);
        }
    }
    (cut(size).map_or(null_mut(), |at| at as *mut u8), true)
}

#[inline(never)]
fn free_middle(block: *mut u8, size: usize) {
    let shared = &MIDDLE_ONES[middle_of(size).0];
    let block: *mut Free = block.cast();
    locked(&shared.busy, || {
        // SAFETY: the block was cut for this class and is not in use any more.
        unsafe { (*block).next = shared.top.load(Ordering::Relaxed) };
        shared.top.store(block, Ordering::Relaxed);
    });
}

fn locked<R>(busy: &AtomicBool, work: impl FnOnce() -> R) -> R {
    let mut tries = 0u32;
    while busy.compare_exchange_weak(false, true, Ordering::Acquire, Ordering::Relaxed).is_err() {
        tries += 1;
        // The thread that has it may have lost its processor.
        if tries % 128 == 0 { std::thread::yield_now() } else { std::hint::spin_loop() }
    }
    let out = work();
    busy.store(false, Ordering::Release);
    out
}

#[cold]
#[inline(never)]
fn hand_over(local: &mut Local, class: usize) {
    let first = std::mem::replace(&mut local.lists[class], null_mut());
    let count = std::mem::replace(&mut local.held[class], if local.gone { FULL } else { 0 });
    if first.is_null() {
        return;
    }
    // Without the count, who takes the list could not tell when it is long: lists would grow on and on while other threads find none.
    // SAFETY: a freed block of this thread.
    unsafe {
        let second = (*first).next;
        if !second.is_null() {
            (*second).below = count as usize as *mut Free;
        }
    }
    let shared = &SHARED[class];
    locked(&shared.busy, || {
        // SAFETY: a freed block of this thread, which nobody else sees before the store.
        unsafe { (*first).below = shared.top.load(Ordering::Relaxed) };
        shared.top.store(first, Ordering::Relaxed);
    });
}

/// A list that was handed over, and how many blocks it has.
fn take_over(class: usize) -> (*mut Free, u32) {
    let shared = &SHARED[class];
    if shared.top.load(Ordering::Relaxed).is_null() {
        return (null_mut(), 0);
    }
    let first = locked(&shared.busy, || {
        let first = shared.top.load(Ordering::Relaxed);
        if !first.is_null() {
            // SAFETY: the first block of a list that was handed over; under the lock it is ours alone.
            shared.top.store(unsafe { (*first).below }, Ordering::Relaxed);
        }
        first
    });
    if first.is_null() {
        return (first, 0);
    }
    // SAFETY: the list is ours now; `hand_over` wrote the count.
    let second = unsafe { (*first).next };
    (first, if second.is_null() { 1 } else { unsafe { (*second).below as usize as u32 } })
}

/// Makes a freed block of the rest of a chunk that has no room for the largest one.
fn free_rest(local: &mut Local) {
    let (at, end) = (local.at, local.end);
    (local.at, local.end) = (0, 0);
    if at == end {
        return;
    }
    let class = class_of(end - at);
    let block = at as *mut Free;
    // SAFETY: bytes of this thread's chunk that no block was cut from: a multiple of 16 below `LARGEST`, so just one block of that size.
    unsafe { (*block).next = local.lists[class] };
    local.lists[class] = block;
    local.held[class] += 1;
}

fn leave_rest(local: &mut Local) {
    let (at, end) = (local.at, local.end);
    // Room for the largest block, so that who takes it can use it.
    if end - at < LARGEST {
        return free_rest(local);
    }
    (local.at, local.end) = (0, 0);
    let rest = at as *mut Free;
    locked(&RESTS.busy, || {
        // SAFETY: bytes of this thread's chunk that no block was cut from. `below` holds where they end.
        unsafe { rest.write(Free { next: RESTS.top.load(Ordering::Relaxed), below: end as *mut Free }) };
        RESTS.top.store(rest, Ordering::Relaxed);
    });
}

/// The start and end of a rest, all zero again.
fn take_rest() -> Option<(usize, usize)> {
    if RESTS.top.load(Ordering::Relaxed).is_null() {
        return None;
    }
    locked(&RESTS.busy, || {
        let rest = RESTS.top.load(Ordering::Relaxed);
        if rest.is_null() {
            return None;
        }
        // SAFETY: it was left by `leave_rest`, and under the lock it is ours alone.
        let Free { next, below } = unsafe { rest.replace(Free { next: null_mut(), below: null_mut() }) };
        RESTS.top.store(next, Ordering::Relaxed);
        Some((rest as usize, below as usize))
    })
}

#[cold]
#[inline(never)]
fn open_region() -> usize {
    locked(&OPENING, || {
        let start = START.load(Ordering::Acquire);
        if start != 0 {
            return start;
        }
        const READ_WRITE: i32 = 1 | 2;
        const PRIVATE_ANONYMOUS_NORESERVE: i32 = 0x02 | 0x20 | 0x4000;
        // SAFETY: a new mapping, at an address of the system's choice.
        let got = unsafe { mmap(null_mut(), REGION + STEP, READ_WRITE, PRIVATE_ANONYMOUS_NORESERVE, -1, 0) } as usize;
        // -1 is a refusal: a limit on the address space.
        let start = if got == usize::MAX || got == 0 { NONE } else { got.next_multiple_of(STEP) };
        NEXT.store(start, Ordering::Relaxed);
        ASKED.store(start, Ordering::Relaxed);
        START.store(start, Ordering::Release);
        start
    })
}

/// The start of the next `size` bytes of the region, all zero; `None` when there is no region or no room in it.
fn cut(size: usize) -> Option<usize> {
    let start = match START.load(Ordering::Acquire) {
        0 => open_region(),
        start => start,
    };
    if start == NONE || NEXT.load(Ordering::Relaxed) >= start + REGION {
        return None;
    }
    let at = NEXT.fetch_add(size, Ordering::Relaxed);
    if at + size > start + REGION {
        return None;
    }
    let mut asked = ASKED.load(Ordering::Relaxed);
    while asked < at + size {
        match ASKED.compare_exchange_weak(asked, asked + STEP, Ordering::Relaxed, Ordering::Relaxed) {
            Ok(_) => {
                const POPULATE_WRITE: i32 = 23;
                // Saves a trip into the kernel for each page. One before 5.14 does not know it, and each page comes when it is touched.
                // SAFETY: inside the region, and what is written there stays.
                unsafe { madvise(asked as *mut u8, STEP, POPULATE_WRITE) };
                asked += STEP;
            }
            Err(now) => asked = now,
        }
    }
    Some(at)
}

/// A block when the thread has no freed one and its chunk has no room.
#[cold]
#[inline(never)]
fn refill(local: &mut Local, class: usize) -> (*mut u8, bool) {
    if local.gone {
        return (null_mut(), false);
    }
    if !local.known {
        local.known = true;
        local.held = [0; CLASSES];
    }
    let (first, count) = take_over(class);
    if !first.is_null() {
        // SAFETY: the list is ours now.
        local.lists[class] = unsafe { (*first).next };
        local.held[class] = count - 1;
        return (first.cast(), false);
    }
    // Another thread was faster with the shared list.
    let size = size_of(class);
    if local.end - local.at >= size {
        let block = local.at;
        local.at += size;
        return (block as *mut u8, true);
    }
    let Some((at, end)) = take_rest().or_else(|| cut(CHUNK).map(|at| (at, at + CHUNK))) else { return (null_mut(), false) };
    if local.end != at {
        free_rest(local);
        local.at = at;
    }
    local.end = end;
    let block = local.at;
    local.at += size;
    (block as *mut u8, true)
}

/// The list holds `KEEP`, or the thread is new or gone and this is its only block. A thread that only frees comes by here too.
#[cold]
#[inline(never)]
fn list_is_full(class: usize) {
    let new = with_local(|local| {
        if local.known {
            if local.gone {
                local.held[class] = 1;
            }
            hand_over(local, class);
            return false;
        }
        local.known = true;
        local.held = [0; CLASSES];
        local.held[class] = 1;
        true
    });
    if new {
        let _ = LEAVING.try_with(|_| ());
    }
}

/// A block of at least `size` bytes (null: there is none) and whether it is fresh, that is, all zero.
#[inline(always)]
fn take(size: usize) -> (*mut u8, bool) {
    let class = class_of(size);
    let (block, fresh, refilled) = with_local(|local| {
        let first = local.lists[class];
        if !first.is_null() {
            // SAFETY: a freed block on this thread's list.
            local.lists[class] = unsafe { (*first).next };
            local.held[class] -= 1;
            return (first.cast(), false, false);
        }
        let size = size_of(class);
        // What was handed over goes first: a chunk is used up otherwise by each new thread, while the shared lists grow.
        if local.end - local.at >= size && SHARED[class].top.load(Ordering::Relaxed).is_null() {
            let block = local.at;
            local.at += size;
            return (block as *mut u8, true, false);
        }
        let (block, fresh) = refill(local, class);
        (block, fresh, true)
    });
    if refilled {
        // From now on the thread hands over what it holds when it ends. Registering that may allocate, so it is done out here.
        let _ = LEAVING.try_with(|_| ());
    }
    (block, fresh)
}

#[inline(always)]
fn is_ours(block: *mut u8) -> bool {
    let start = START.load(Ordering::Relaxed);
    start > NONE && (block as usize).wrapping_sub(start) < REGION
}

pub struct Blocks;

// Not inlined: copied to every place that takes or gives back memory, these were a sixth of the program, and no build got faster for it.
//
// SAFETY: a block is cut once and then either in use or on one list, so blocks do not overlap. It has the size of its class, which is at least
// what was asked for, and starts at a multiple of 16, as chunks and all sizes are multiples of 16. A block outside of the region is the system's.
unsafe impl GlobalAlloc for Blocks {
    #[inline(never)]
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        if is_small(&layout) {
            let (block, _) = take(layout.size());
            if !block.is_null() {
                return block;
            }
        } else if is_middle(&layout) {
            let (block, _) = take_middle(layout.size());
            if !block.is_null() {
                return block;
            }
        }
        unsafe { System.alloc(layout) }
    }

    #[inline(never)]
    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        if is_small(&layout) {
            let (block, fresh) = take(layout.size());
            if !block.is_null() {
                if !fresh {
                    unsafe { block.write_bytes(0, layout.size()) };
                }
                return block;
            }
        } else if is_middle(&layout) {
            let (block, fresh) = take_middle(layout.size());
            if !block.is_null() {
                if !fresh {
                    unsafe { block.write_bytes(0, layout.size()) };
                }
                return block;
            }
        }
        unsafe { System.alloc_zeroed(layout) }
    }

    #[inline(never)]
    unsafe fn dealloc(&self, block: *mut u8, layout: Layout) {
        if !is_ours(block) {
            return unsafe { System.dealloc(block, layout) };
        }
        if is_middle(&layout) {
            return free_middle(block, layout.size());
        }
        let class = class_of(layout.size());
        let full = with_local(|local| {
            let block: *mut Free = block.cast();
            unsafe { (*block).next = local.lists[class] };
            local.lists[class] = block;
            local.held[class] += 1;
            local.held[class] as usize * size_of(class) > KEEP
        });
        if full {
            list_is_full(class);
        }
    }

    #[inline(never)]
    unsafe fn realloc(&self, block: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        if !is_ours(block) {
            // It stays with the system, also when it becomes small.
            return unsafe { System.realloc(block, layout, size) };
        }
        if is_middle(&layout) {
            if size > LARGEST && size <= MIDDLE && middle_of(size) == middle_of(layout.size()) {
                return block;
            }
        } else if size <= LARGEST {
            let (old, new) = (class_of(layout.size()), class_of(size));
            if new == old {
                return block;
            }
            // The last block of the chunk grows where it is, unless there is a freed one of the new size. (Growing always, a server that fills
            // the same lists on each rebuild takes new bytes every time, and the blocks of the last size pile up.)
            let more = size_of(new).saturating_sub(size_of(old));
            let grown = more > 0
                && with_local(|local| {
                    let freed = !local.lists[new].is_null() || !SHARED[new].top.load(Ordering::Relaxed).is_null();
                    let last = !freed && block as usize + size_of(old) == local.at && local.end - local.at >= more;
                    if last {
                        local.at += more;
                    }
                    last
                });
            if grown {
                return block;
            }
        }
        // SAFETY: the caller promises that `size` is a valid one for this alignment.
        let to = unsafe { self.alloc(Layout::from_size_align_unchecked(size, layout.align())) };
        if !to.is_null() {
            unsafe {
                std::ptr::copy_nonoverlapping(block, to, layout.size().min(size));
                self.dealloc(block, layout);
            }
        }
        to
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_class_is_the_smallest_that_holds_the_size() {
        for size in 0..=LARGEST {
            let class = class_of(size);
            assert!(class < CLASSES && size_of(class) >= size && size_of(class) % 16 == 0, "{size}");
            assert!(class == 0 || size_of(class - 1) < size, "{size}");
        }
        assert_eq!(size_of(CLASSES - 1), LARGEST);
    }

    #[test]
    fn a_middle_class_is_the_smallest_that_holds_the_size() {
        let mut last = (0, LARGEST);
        for size in LARGEST + 1..=128 << 10 {
            let (class, bytes) = middle_of(size);
            assert!(class < MIDDLES && bytes >= size && bytes % 16 == 0, "{size}");
            assert!((class, bytes) == last || last.1 == size - 1 && (class == last.0 + 1 || class == 0), "{size}");
            last = (class, bytes);
        }
        assert_eq!(last, (MIDDLES - 1, 128 << 10));
    }

    #[test]
    fn a_block_that_grows_and_shrinks_keeps_its_bytes() {
        for start in [1usize, 16, 17, 250, 256, 257, 511, 512, 513, 5000, 900_000] {
            let mut layout = Layout::from_size_align(start, 8).unwrap();
            unsafe {
                let mut block = Blocks.alloc(layout);
                (0..start).for_each(|i| block.add(i).write(i as u8));
                let mut good = start;
                for size in [start + 1, start * 2, 3000, 40, 512, 513, 640, 641, 100_000, 128 << 10, (128 << 10) + 1, 7] {
                    block = Blocks.realloc(block, layout, size);
                    layout = Layout::from_size_align(size, 8).unwrap();
                    good = good.min(size);
                    assert!((0..good).all(|i| block.add(i).read() == i as u8), "{start} to {size}");
                }
                Blocks.dealloc(block, layout);
            }
        }
    }

    #[test]
    fn a_used_block_is_zeroed_when_that_is_asked_for() {
        for size in [208, 5000] {
            let layout = Layout::from_size_align(size, 16).unwrap();
            unsafe {
                let blocks: Vec<*mut u8> = (0..300).map(|_| Blocks.alloc(layout)).collect();
                for &block in &blocks {
                    block.write_bytes(0xff, size);
                    Blocks.dealloc(block, layout);
                }
                for _ in 0..300 {
                    let block = Blocks.alloc_zeroed(layout);
                    assert!((0..size).all(|i| block.add(i).read() == 0));
                }
            }
        }
    }

    /// Eight threads allocate, write, pass half of it to the next thread, check what they got and free it.
    #[test]
    fn blocks_of_several_threads_do_not_overlap() {
        let (senders, receivers): (Vec<_>, Vec<_>) = (0..8).map(|_| std::sync::mpsc::channel::<Vec<Box<[u64]>>>()).unzip();
        std::thread::scope(|scope| {
            for (me, from) in receivers.into_iter().enumerate() {
                let to = senders[(me + 1) % 8].clone();
                scope.spawn(move || {
                    for round in 0..60u64 {
                        let mark = (me as u64) << 32 | round;
                        let make = |n: u64| (0..n).map(|i| vec![mark + i; (i * 7 % 90) as usize + 1].into_boxed_slice()).collect::<Vec<_>>();
                        let (kept, sent) = (make(200), make(200));
                        to.send(sent).unwrap();
                        let got = from.recv().unwrap();
                        for list in [&kept, &got] {
                            for (i, block) in list.iter().enumerate() {
                                assert!(block.len() == i * 7 % 90 + 1 && block.iter().all(|&v| v == block[0]) && block[0] & 0xffff_ffff == round + i as u64);
                            }
                        }
                    }
                });
            }
        });
    }

    /// What the region hands out while `round` runs again and again, after a first time for the lists to fill. The other tests here take some
    /// at the same time, but not for each round.
    fn taken_by(rounds: usize, mut round: impl FnMut()) -> usize {
        (0..rounds / 10).for_each(|_| round());
        let before = NEXT.load(Ordering::Relaxed);
        (0..rounds).for_each(|_| round());
        NEXT.load(Ordering::Relaxed) - before
    }

    /// As a server does: each rebuild has new threads, and some of them only free.
    #[test]
    fn threads_that_end_leave_nothing_behind() {
        let layout = Layout::from_size_align(500, 8).unwrap();
        let taken = taken_by(4000, || {
            let blocks = std::thread::spawn(move || (0..20).map(|_| unsafe { Blocks.alloc(layout) } as usize).collect::<Vec<_>>()).join().unwrap();
            std::thread::spawn(move || blocks.into_iter().for_each(|block| unsafe { Blocks.dealloc(block as *mut u8, layout) })).join().unwrap();
        });
        assert!(taken < 4 << 20, "{taken} bytes in 4000 rounds");
    }

    /// Threads that live on, as those of a server do, and pass blocks around: the lists they take over must not grow on and on in their hands.
    #[test]
    fn threads_that_live_on_do_not_hoard() {
        let layout = Layout::from_size_align(500, 8).unwrap();
        let (senders, receivers): (Vec<_>, Vec<_>) = (0..4).map(|_| std::sync::mpsc::channel::<Vec<usize>>()).unzip();
        let (back, done) = std::sync::mpsc::channel::<()>();
        for from in receivers {
            let back = back.clone();
            std::thread::spawn(move || {
                for list in from {
                    let own: Vec<usize> = (0..7).map(|_| unsafe { Blocks.alloc(layout) } as usize).collect();
                    list.into_iter().chain(own).for_each(|block| unsafe { Blocks.dealloc(block as *mut u8, layout) });
                    back.send(()).unwrap();
                }
            });
        }
        let mut at = 0;
        let taken = taken_by(20_000, || {
            let blocks = (0..5).map(|_| unsafe { Blocks.alloc(layout) } as usize).collect();
            at += 1;
            senders[at % 4].send(blocks).unwrap();
            done.recv().unwrap();
        });
        assert!(taken < 4 << 20, "{taken} bytes in 20000 rounds");
    }

    /// A list that is filled one by one grows through all sizes; its last block must be found again by the next one.
    #[test]
    fn a_list_that_grows_again_takes_no_new_bytes() {
        let taken = taken_by(100_000, || {
            let mut list = Vec::new();
            (0..100u64).for_each(|i| list.push(i));
            assert_eq!(std::hint::black_box(&list).len(), 100);
        });
        assert!(taken < 4 << 20, "{taken} bytes in 100000 rounds");
    }

    /// As a server does: one thread allocates, another frees, for a long time. The region must not be used up by that.
    #[test]
    fn what_another_thread_frees_comes_back() {
        let layout = Layout::from_size_align(400, 8).unwrap();
        let (to, from) = std::sync::mpsc::channel::<Vec<usize>>();
        let mut seen = std::collections::HashSet::new();
        std::thread::scope(|scope| {
            let (back, done) = std::sync::mpsc::channel::<()>();
            scope.spawn(move || {
                for list in from {
                    list.into_iter().for_each(|block| unsafe { Blocks.dealloc(block as *mut u8, layout) });
                    back.send(()).unwrap();
                }
            });
            for _ in 0..200 {
                let blocks: Vec<usize> = (0..100).map(|_| unsafe { Blocks.alloc(layout) } as usize).collect();
                seen.extend(blocks.iter().copied());
                to.send(blocks).unwrap();
                done.recv().unwrap();
            }
            drop(to);
        });
        assert!(seen.len() < 1000, "{} different blocks for 100 at a time", seen.len());
    }
}
