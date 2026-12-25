//! Running independent work on several threads, with the results in the order of the work.
//!
//! The threads are started when they are first wanted and stay for the next call: a build has a dozen steps that are shared out, and
//! starting a set of threads for each cost about a fifth of a millisecond every time. Waking one still costs a few microseconds, so a caller
//! with little to do should not use this: see `worth_it`.

use std::any::Any;
use std::collections::VecDeque;
use std::panic::{AssertUnwindSafe, catch_unwind, resume_unwind};
use std::sync::{Arc, Condvar, Mutex};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

/// Threads to use: one per core the process may run on. Asking the system takes tens of microseconds (it reads the cgroup limits), and
/// the answer is wanted for every module of a build, so it is asked once.
pub fn workers() -> usize {
    static WORKERS: std::sync::OnceLock<usize> = std::sync::OnceLock::new();
    *WORKERS.get_or_init(|| std::thread::available_parallelism().map_or(1, |n| n.get()))
}

/// Whether `bytes` of work in `items` pieces is enough to pay for starting threads. Of a few pieces, only when they are big ones.
pub fn worth_it(items: usize, bytes: usize) -> bool {
    bytes >= 48 * 1024 && (items >= 4 || items >= 2 && bytes >= 256 * 1024) && workers() > 1
}

/// `f(0)`, `f(1)`, ... `f(n - 1)`, each taken by the first free thread (the caller's thread is one of them), results in order.
pub fn map<T: Send>(n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    map_on(workers(), n, f)
}

/// `map` for items of uneven size: the biggest are taken first, so that no thread starts a long one when the others are nearly done.
pub fn map_big_first<T: Send>(n: usize, size: impl Fn(usize) -> usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let mut order: Vec<usize> = (0..n).collect();
    order.sort_by_key(|&i| std::cmp::Reverse(size(i)));
    let mut made: Vec<Option<T>> = (0..n).map(|_| None).collect();
    for (&i, result) in order.iter().zip(map(n, |k| f(order[k]))) {
        made[i] = Some(result);
    }
    made.into_iter().map(|r| r.expect("every item ran")).collect()
}

/// What `f` finds in `0..n`, given a stretch of it at a time: side by side when there is `much`, in the order of the numbers either way.
pub fn gather<T: Send>(n: usize, much: usize, f: impl Fn(std::ops::Range<usize>) -> Vec<T> + Sync) -> Vec<T> {
    if n < much || workers() < 2 {
        return f(0..n);
    }
    let stretch = n.div_ceil(workers() * 4).max(1);
    let parts = map(n.div_ceil(stretch), |i| f(i * stretch..((i + 1) * stretch).min(n)));
    let mut out = Vec::with_capacity(parts.iter().map(Vec::len).sum());
    parts.into_iter().for_each(|part| out.extend(part));
    out
}

/// `map` on no more than `threads` threads.
pub fn map_on<T: Send>(threads: usize, n: usize, f: impl Fn(usize) -> T + Sync) -> Vec<T> {
    let threads = threads.min(n);
    if threads < 2 {
        return (0..n).map(f).collect();
    }
    let next = AtomicUsize::new(0);
    let done: Mutex<Vec<Option<T>>> = Mutex::new((0..n).map(|_| None).collect());
    help(threads - 1, &|_| {
        loop {
            let i = next.fetch_add(1, Ordering::Relaxed);
            if i >= n {
                break;
            }
            let result = f(i);
            done.lock().expect("results")[i] = Some(result);
            between();
        }
    });
    done.into_inner().expect("results").into_iter().map(|r| r.expect("every item ran")).collect()
}

/// `out.push_str(text)`, by several threads when the text is long: copying megabytes takes as long as the rest of a rebuild.
pub fn push_str(out: &mut String, text: &str) {
    const PART: usize = 1 << 20;
    if text.len() < 2 * PART || workers() < 2 {
        return out.push_str(text);
    }
    struct Room(*mut u8);
    // SAFETY: the threads write to parts that do not overlap (see below).
    unsafe impl Sync for Room {}
    impl Room {
        fn part(&self, at: usize) -> *mut u8 {
            // SAFETY: `at` is within the room reserved below.
            unsafe { self.0.add(at) }
        }
    }
    out.reserve(text.len());
    let from = out.len();
    let room = Room(out.as_mut_ptr().wrapping_add(from));
    map(text.len().div_ceil(PART), |i| {
        let part = &text.as_bytes()[i * PART..text.len().min((i + 1) * PART)];
        // SAFETY: there is room for all of `text` after `from`; part `i` goes to its own place in it; `text` is borrowed, so it is not in `out`.
        unsafe { std::ptr::copy_nonoverlapping(part.as_ptr(), room.part(i * PART), part.len()) };
    });
    // SAFETY: `map` returns when every part is written, and together they are `text`, which is UTF-8.
    unsafe { out.as_mut_vec().set_len(from + text.len()) };
}

/// What `a` and `b` return. They run side by side when a thread is free, else one after the other.
pub fn join<A: Send, B: Send>(a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B + Send) -> (A, B) {
    if workers() < 2 {
        return (a(), b());
    }
    let (first, second) = (Mutex::new((Some(a), None)), Mutex::new((Some(b), None)));
    help(1, &|_| {
        // Each is taken by who comes first, and run with the lock given back.
        let mine = first.lock().expect("first").0.take();
        if let Some(a) = mine {
            let result = a();
            first.lock().expect("first").1 = Some(result);
        }
        let mine = second.lock().expect("second").0.take();
        if let Some(b) = mine {
            let result = b();
            second.lock().expect("second").1 = Some(result);
        }
    });
    let done = "both ran";
    (first.into_inner().expect("first").1.expect(done), second.into_inner().expect("second").1.expect(done))
}

/// The stack of the threads that walk a whole syntax tree, in bytes: as much as the one thread the program runs on has, so that a
/// module with a very deep expression is as safe on a helper thread as on the main one. The memory is only reserved, not used.
pub const DEEP_STACK: usize = 1 << 30;

/// Work that several threads do together: each that comes to help calls it once, and it returns when there is nothing left to take. It can ask for
/// more help as it goes.
type Work<'a> = dyn Fn(&Team) + Sync + 'a;

/// Those who do one piece of `Work`, and a call for one more to join them.
#[derive(Clone)]
pub struct Team {
    /// The caller's, for as long as `Progress::helping` is not 0 or the call is in the queue (see `help`).
    work: *const Work<'static>,
    progress: Arc<Progress>,
    /// The call was made by a thread that does a piece of other work.
    inner: bool,
}

// SAFETY: what `work` points to is `Sync`, and `help` keeps it alive while another thread can reach it.
unsafe impl Send for Team {}
// SAFETY: as above; a `Team` is only read through a reference.
unsafe impl Sync for Team {}

/// How a piece of work is going. It is shared, and not the caller's, so that the last helper can still touch it when the caller has gone on.
#[derive(Default)]
struct Progress {
    state: Mutex<State>,
    done: Condvar,
}

#[derive(Default)]
struct State {
    /// The threads that have taken the call and not finished.
    helping: usize,
    panic: Option<Box<dyn Any + Send>>,
}

#[derive(Default)]
struct Pool {
    calls: VecDeque<Team>,
    /// The threads that wait for a call.
    idle: usize,
    /// Those that look for one before they do (`soon`).
    looking: usize,
    threads: usize,
}

static POOL: Mutex<Pool> = Mutex::new(Pool { calls: VecDeque::new(), idle: 0, looking: 0, threads: 0 });
static CALLED: Condvar = Condvar::new();
/// How many calls the queue holds, for those who look at it without the lock.
static CALLS: AtomicUsize = AtomicUsize::new(0);
/// How many of the calls in the queue are from inside other work.
static INNER: AtomicUsize = AtomicUsize::new(0);

thread_local! {
    /// How many pieces of work this thread is in.
    static DEPTH: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

/// Does the work of a call taken from the queue, which `helping` counts already.
fn answer(call: Team) {
    DEPTH.set(DEPTH.get() + 1);
    // SAFETY: the call was in the queue, so `help` had not returned, and it does not before `helping` is 0 again.
    let result = catch_unwind(AssertUnwindSafe(|| unsafe { (*call.work)(&call) }));
    DEPTH.set(DEPTH.get() - 1);
    let mut state = call.progress.state.lock().expect("progress");
    state.helping -= 1;
    if let Err(panic) = result {
        state.panic.get_or_insert(panic);
    }
    if state.helping == 0 {
        call.progress.done.notify_one();
    }
}

/// Between two items of a list, or two steps of one: helps those who asked from inside an item of their own first. An item that asks for help is a
/// long one, and the list is done no sooner than its longest.
///
/// Only a thread that is in no work but the list's does: what it takes can wait for something, and so can what is under it. Nothing may wait for
/// the rest of an item that calls this (a value another thread was promised), or two items could wait for each other.
pub fn between() {
    if DEPTH.get() != 1 {
        return;
    }
    while INNER.load(Ordering::Relaxed) > 0 {
        let call = {
            let mut pool = POOL.lock().expect("pool");
            let Some(at) = pool.calls.iter().position(|c| c.inner) else { return };
            let call = pool.calls.remove(at).expect("a call");
            CALLS.store(pool.calls.len(), Ordering::Relaxed);
            INNER.fetch_sub(1, Ordering::Relaxed);
            call.progress.state.lock().expect("progress").helping += 1;
            call
        };
        answer(call);
    }
}

/// Whether someone waits for the help that `between` gives.
pub(crate) fn called_from_inside() -> bool {
    INNER.load(Ordering::Relaxed) > 0
}

/// Looks whether `ready` comes true within a millisecond. The steps of a build follow each other faster than that, and there are a dozen or more in
/// ten milliseconds: a thread that sleeps between two of them has to be woken, which takes about as long as a small step does. All but the first
/// looks offer the processor to others in between. When one of them takes it, the machine has more to do than it has processors (other builds, say),
/// and this thread is better asleep. It is only a hint: what is waited for is looked at under its lock after it.
pub(crate) fn soon(ready: impl Fn() -> bool) {
    const ALONE: Duration = Duration::from_micros(50);
    const WHOLE: Duration = Duration::from_millis(1);
    // An offer that no one takes is back in less than one microsecond.
    const TAKEN: Duration = Duration::from_micros(10);
    if workers() < 2 {
        return;
    }
    let from = Instant::now();
    let mut now = Duration::ZERO;
    while !ready() && now < WHOLE {
        if now < ALONE {
            for _ in 0..20 {
                std::hint::spin_loop();
            }
            now = from.elapsed();
        } else {
            std::thread::yield_now();
            let before = std::mem::replace(&mut now, from.elapsed());
            if now - before > TAKEN {
                return;
            }
        }
    }
}

/// Takes a lock that is never held for long. The library's own way is to sleep after about a hundred looks at it, and to be woken takes 30 us, which
/// is many times what the one who has the lock needs.
pub(crate) fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    for _ in 0..100 {
        if let Ok(guard) = mutex.try_lock() {
            return guard;
        }
        for _ in 0..8 {
            std::hint::spin_loop();
        }
    }
    mutex.lock().unwrap()
}

/// A thread of the pool: takes calls for as long as the program runs.
fn helper() {
    let mut pool = POOL.lock().expect("pool");
    // Whether it has looked for a call since the last one.
    let mut looked = false;
    loop {
        let Some(call) = pool.calls.pop_front() else {
            if !looked {
                looked = true;
                pool.looking += 1;
                drop(pool);
                soon(|| CALLS.load(Ordering::Relaxed) > 0);
                pool = POOL.lock().expect("pool");
                pool.looking -= 1;
                continue;
            }
            looked = false;
            pool.idle += 1;
            pool = CALLED.wait(pool).expect("pool");
            pool.idle -= 1;
            continue;
        };
        // Counted before the lock is given back: from here `help` waits for this thread.
        looked = false;
        CALLS.store(pool.calls.len(), Ordering::Relaxed);
        call.progress.state.lock().expect("progress").helping += 1;
        if call.inner {
            INNER.fetch_sub(1, Ordering::Relaxed);
        }
        drop(pool);
        answer(call);
        pool = POOL.lock().expect("pool");
    }
}

impl Team {
    /// Asks for `helpers` more threads. They come when they are free, or not at all.
    pub fn ask(&self, helpers: usize) {
        if helpers == 0 {
            return;
        }
        let (wake, start) = {
            let mut pool = POOL.lock().expect("pool");
            pool.calls.extend(std::iter::repeat_n(self.clone(), helpers));
            CALLS.store(pool.calls.len(), Ordering::Relaxed);
            if self.inner {
                INNER.fetch_add(helpers, Ordering::Relaxed);
            }
            let waiting = pool.calls.len();
            let start = waiting.saturating_sub(pool.idle + pool.looking).min(workers().saturating_sub(1).saturating_sub(pool.threads));
            pool.threads += start;
            (helpers.saturating_sub(pool.looking).min(pool.idle), start)
        };
        for _ in 0..wake {
            CALLED.notify_one();
        }
        for _ in 0..start {
            // Any work may come to any of them, so each has the stack the deepest needs.
            if std::thread::Builder::new().name("rkp helper".to_string()).stack_size(DEEP_STACK).spawn(helper).is_err() {
                // No room for another stack: the threads there are, this one among them, do all of it.
                POOL.lock().expect("pool").threads -= 1;
            }
        }
    }
}

/// Runs `work` on this thread and on up to `helpers` others, and returns when all of them are done with it. This thread never waits for one that
/// has not begun, so work may ask for help with work of its own. A panic on any of the threads is raised here.
pub fn help(helpers: usize, work: &Work<'_>) {
    let progress = Arc::new(Progress::default());
    // SAFETY: only the lifetime changes. Every copy of the pointer is in the queue, from where it is removed below, or with a thread that is
    // counted in `helping`, which is waited for below; nothing between the two returns or unwinds.
    let team = Team { work: unsafe { std::mem::transmute::<*const Work<'_>, *const Work<'static>>(work) }, progress: progress.clone(), inner: DEPTH.get() > 0 };
    team.ask(helpers);
    DEPTH.set(DEPTH.get() + 1);
    let own = catch_unwind(AssertUnwindSafe(|| work(&team)));
    DEPTH.set(DEPTH.get() - 1);
    // What no one has taken is not needed any more.
    {
        let mut pool = POOL.lock().expect("pool");
        let before = pool.calls.len();
        pool.calls.retain(|c| !Arc::ptr_eq(&c.progress, &progress));
        CALLS.store(pool.calls.len(), Ordering::Relaxed);
        if team.inner {
            INNER.fetch_sub(before - pool.calls.len(), Ordering::Relaxed);
        }
    }
    soon(|| progress.state.try_lock().is_ok_and(|state| state.helping == 0));
    let mut state = progress.state.lock().expect("progress");
    while state.helping > 0 {
        state = progress.done.wait(state).expect("progress");
    }
    let panic = state.panic.take();
    drop(state);
    if let Err(panic) = own {
        resume_unwind(panic);
    }
    if let Some(panic) = panic {
        resume_unwind(panic);
    }
}

/// For `RATHKIT_TIMING`: the resident size now and at its peak (Linux; empty elsewhere).
pub fn memory_note() -> String {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |name: &str| status.lines().find_map(|l| l.strip_prefix(name)).and_then(|v| v.trim().trim_end_matches("kB").trim().parse::<u64>().ok());
    match (field("VmRSS:"), field("VmHWM:")) {
        (Some(now), Some(peak)) => format!("  [rss {} MB, peak {} MB]", now / 1024, peak / 1024),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_biggest_go_first_and_the_results_keep_their_order() {
        let sizes = [3usize, 90, 7, 0, 90, 12, 41];
        let turn = AtomicUsize::new(0);
        let taken: Vec<AtomicUsize> = sizes.iter().map(|_| AtomicUsize::new(0)).collect();
        let made = map_big_first(sizes.len(), |i| sizes[i], |i| {
            taken[i].store(turn.fetch_add(1, Ordering::SeqCst), Ordering::SeqCst);
            i * 10
        });
        assert_eq!(made, [0, 10, 20, 30, 40, 50, 60]);
        assert_eq!(turn.load(Ordering::SeqCst), sizes.len(), "each ran once");
        if workers() < 2 {
            let order: Vec<usize> = taken.iter().map(|t| t.load(Ordering::SeqCst)).collect();
            assert_eq!(order, [5, 0, 4, 6, 1, 3, 2]);
        }
        assert!(map_big_first(0, |_| 0, |i| i).is_empty());
    }

    #[test]
    fn what_is_gathered_keeps_its_order() {
        let odd = |r: std::ops::Range<usize>| r.filter(|i| i % 3 == 1).collect::<Vec<_>>();
        for n in [0, 1, 7, 100, 1001] {
            assert_eq!(gather(n, 0, odd), odd(0..n));
            assert_eq!(gather(n, usize::MAX, odd), odd(0..n));
        }
    }

    #[test]
    fn results_come_back_in_order() {
        let out = map(1000, |i| i * 3);
        assert_eq!(out, (0..1000).map(|i| i * 3).collect::<Vec<_>>());
    }

    #[test]
    fn every_item_runs_once() {
        let count = AtomicUsize::new(0);
        let out = map(257, |i| {
            count.fetch_add(1, Ordering::Relaxed);
            i
        });
        assert_eq!(count.load(Ordering::Relaxed), 257);
        assert_eq!(out.len(), 257);
    }

    #[test]
    fn work_can_share_out_work_of_its_own() {
        for _ in 0..50 {
            let out = map(20, |i| map(30, |j| map(5, |k| i * j + k).iter().sum::<usize>()).iter().sum::<usize>());
            assert_eq!(out, (0..20).map(|i| (0..30).map(|j| 5 * i * j + 10).sum()).collect::<Vec<usize>>());
        }
    }

    #[test]
    fn many_callers_share_the_threads() {
        std::thread::scope(|scope| {
            for t in 0..8 {
                scope.spawn(move || {
                    for round in 0..300 {
                        // What the work borrows is gone right after the call.
                        let text = vec![t * round; 40];
                        assert_eq!(map(text.len(), |i| text[i] + i), (0..40).map(|i| t * round + i).collect::<Vec<_>>());
                    }
                });
            }
        });
        assert!(POOL.lock().unwrap().threads < workers().max(2));
    }

    #[test]
    fn a_panic_reaches_the_caller_and_the_threads_go_on() {
        for round in 0..100 {
            let borrowed = vec![round; 64];
            let result = catch_unwind(AssertUnwindSafe(|| map(64, |i| if i == round % 64 { panic!("item {i}") } else { borrowed[i] })));
            assert_eq!(result.unwrap_err().downcast_ref::<String>().unwrap(), &format!("item {}", round % 64));
            assert_eq!(map(64, |i| i).len(), 64);
        }
    }

    #[test]
    fn joined_work_returns_both_results() {
        for i in 0..500 {
            let text = format!("{i}");
            let (a, (b, c)) = join(|| text.len(), || join(|| map(9, |k| k + i), || text.clone()));
            assert_eq!((a, b, c), (text.len(), (0..9).map(|k| k + i).collect(), text.clone()));
        }
        assert!(catch_unwind(|| join(|| 1, || -> usize { panic!("second") })).is_err());
    }

    #[test]
    fn a_long_text_is_appended_whole() {
        for len in [0, 1, (2 << 20) - 1, 2 << 20, (2 << 20) + 1, (5 << 20) + 12345] {
            let text: String = (0..).map(|i| char::from(b'a' + (i % 23) as u8)).take(len).collect();
            for before in ["", "before\u{e9}"] {
                let mut out = before.to_string();
                push_str(&mut out, &text);
                out.push('.');
                assert!(out == format!("{before}{text}."), "{len} bytes");
            }
        }
    }

    #[test]
    fn nothing_and_one_item() {
        assert!(map(0, |i| i).is_empty());
        assert_eq!(map(1, |i| i + 7), vec![7]);
    }

    #[test]
    fn small_work_is_not_worth_threads() {
        assert!(!worth_it(1, 10 << 20));
        assert!(!worth_it(2, 100 << 10));
        assert!(!worth_it(100, 1024));
    }
}
