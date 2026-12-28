//! This example alone wraps the system allocator. A constant, destructor-free
//! thread local keeps other threads out of the active sample.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub alloc: u64,
    pub zeroed: u64,
    pub realloc: u64,
    pub bytes: u64,
}

thread_local! {
    static SAMPLE: Cell<Option<Counts>> = const { Cell::new(None) };
}

fn record(bytes: usize, field: fn(&mut Counts) -> &mut u64) {
    // Allocator callbacks must neither allocate nor unwind, including at
    // thread teardown and on overflow.
    let _ = SAMPLE.try_with(|sample| {
        if let Some(mut counts) = sample.get() {
            let requests = field(&mut counts);
            *requests = requests.saturating_add(1);
            counts.bytes = counts.bytes.saturating_add(bytes as u64);
            sample.set(Some(counts));
        }
    });
}

struct CountingSystem;

#[global_allocator]
static ALLOCATOR: CountingSystem = CountingSystem;

// SAFETY: the wrapper forwards every pointer, size and layout unchanged to
// the same allocator. The counter never reads or writes the allocation.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for CountingSystem {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        record(layout.size(), |c| &mut c.alloc);
        // SAFETY: the caller supplies the required valid, nonzero layout.
        unsafe { System.alloc(layout) }
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        record(layout.size(), |c| &mut c.zeroed);
        // SAFETY: the caller supplies the required valid, nonzero layout.
        unsafe { System.alloc_zeroed(layout) }
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        record(new_size, |c| &mut c.realloc);
        // SAFETY: the caller supplies a live allocation, its original
        // layout and a valid new size. All allocations come from System.
        unsafe { System.realloc(ptr, layout, new_size) }
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the original allocation and layout belong to System.
        unsafe { System.dealloc(ptr, layout) }
    }
}

/// Stop counting before the caller inspects or drops the operation's result.
pub fn measure<T>(operation: impl FnOnce() -> T) -> (T, Counts) {
    struct Reset;
    impl Drop for Reset {
        fn drop(&mut self) {
            SAMPLE.with(|sample| sample.set(None));
        }
    }
    SAMPLE.with(|sample| {
        assert!(sample.get().is_none(), "nested allocation sample");
        let _reset = Reset;
        sample.set(Some(Counts::default()));
        let output = operation();
        let counts = sample.take().unwrap();
        (output, counts)
    })
}

pub fn check() {
    assert_eq!(measure(|| ()).1, Counts::default());
    let (data, counts) = measure(|| std::hint::black_box(vec![1_u8; 1024]));
    assert!(counts.alloc + counts.zeroed > 0);
    assert!(counts.bytes >= 1024);
    drop(data);
    assert_eq!(measure(|| ()).1, Counts::default());
}

#[test]
fn concurrent_samples_record_only_their_own_requests() {
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let other = scope.spawn(|| {
            measure(|| {
                barrier.wait();
                let data = std::hint::black_box(vec![0_u8; 65_536]);
                barrier.wait();
                data
            })
        });
        let ((), local) = measure(|| {
            barrier.wait();
            barrier.wait();
        });
        let (data, remote) = other.join().unwrap();
        assert!(remote.bytes >= data.len() as u64);
        assert!(local.bytes < data.len() as u64);
    });
    check();
}
