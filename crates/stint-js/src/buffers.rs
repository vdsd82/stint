//! The memory of a page's `ArrayBuffer`s, which V8's heap limit leaves out.
//!
//! A script that asks for more than its engine may have gets a `RangeError`,
//! as it does in a browser that has run out.

use std::alloc::{Layout, alloc, alloc_zeroed, dealloc};
use std::ffi::c_void;
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, AtomicUsize, Ordering};

/// The most bytes the buffers of one engine take together, unless it is told
/// otherwise.
const MOST: usize = 1 << 30;

/// V8 may put any typed array in a buffer.
const ALIGN: usize = 16;

/// No buffer is being refused.
const IDLE: u8 = 0;
/// One was. V8 collects garbage to try again, and says that memory is full.
const REFUSED: u8 = 1;
/// V8 has said so, and tries once more.
const LAST_TRY: u8 = 2;

/// The buffers of one engine.
pub(crate) struct Buffers {
    /// The most bytes they may take.
    most: usize,
    /// The bytes in use.
    used: AtomicUsize,
    state: AtomicU8,
}

impl Buffers {
    pub(crate) fn new(most: Option<usize>) -> Self {
        Self {
            most: most.unwrap_or(MOST),
            used: AtomicUsize::new(0),
            state: AtomicU8::new(IDLE),
        }
    }

    /// The bytes in use.
    pub(crate) fn used(&self) -> usize {
        self.used.load(Ordering::Relaxed)
    }

    /// Set `len` bytes aside. Whether there was room for them.
    fn take(&self, len: usize) -> bool {
        let taken = self
            .used
            .try_update(Ordering::Relaxed, Ordering::Relaxed, |used| {
                used.checked_add(len).filter(|used| *used <= self.most)
            })
            .is_ok();
        let refused = !taken && self.state.load(Ordering::Relaxed) != LAST_TRY;
        self.state
            .store(if refused { REFUSED } else { IDLE }, Ordering::Relaxed);
        taken
    }

    /// Whether V8 says that memory is full because a buffer was refused. The
    /// script gets an error for that and may go on.
    pub(crate) fn explain_full_memory(&self) -> bool {
        self.state
            .compare_exchange(REFUSED, LAST_TRY, Ordering::Relaxed, Ordering::Relaxed)
            .is_ok()
    }

    fn give_back(&self, len: usize) {
        self.used.fetch_sub(len, Ordering::Relaxed);
    }

    fn get(&self, len: usize, allocate: unsafe fn(Layout) -> *mut u8) -> *mut c_void {
        // No allocation may be empty.
        let Ok(layout) = Layout::from_size_align(len.max(1), ALIGN) else {
            return std::ptr::null_mut();
        };
        if !self.take(len) {
            return std::ptr::null_mut();
        }
        #[allow(unsafe_code)]
        // SAFETY: the layout is not empty.
        let data = unsafe { allocate(layout) };
        if data.is_null() {
            self.give_back(len);
        }
        data.cast()
    }
}

#[allow(unsafe_code)]
unsafe extern "C" fn allocate(buffers: &Buffers, len: usize) -> *mut c_void {
    buffers.get(len, alloc_zeroed)
}

#[allow(unsafe_code)]
unsafe extern "C" fn allocate_uninitialized(buffers: &Buffers, len: usize) -> *mut c_void {
    buffers.get(len, alloc)
}

#[allow(unsafe_code)]
unsafe extern "C" fn free(buffers: &Buffers, data: *mut c_void, len: usize) {
    if data.is_null() {
        return;
    }
    if let Ok(layout) = Layout::from_size_align(len.max(1), ALIGN) {
        // SAFETY: V8 frees what `Buffers::get` gave it, once, with the
        // length it asked for, which makes the same layout.
        unsafe { dealloc(data.cast(), layout) };
        buffers.give_back(len);
    }
}

#[allow(unsafe_code)]
unsafe extern "C" fn drop(buffers: *const Buffers) {
    // SAFETY: the pointer is from `Arc::into_raw` in `allocator`, and V8
    // drops an allocator once.
    std::mem::drop(unsafe { Arc::from_raw(buffers) });
}

/// An allocator with its own limit, for one isolate.
#[allow(unsafe_code)]
pub(crate) fn allocator(buffers: Arc<Buffers>) -> v8::UniqueRef<v8::Allocator> {
    const TABLE: &v8::RustAllocatorVtable<Buffers> = &v8::RustAllocatorVtable {
        allocate,
        allocate_uninitialized,
        free,
        drop,
        max_allocation_size: None,
    };
    // SAFETY: the handle is an `Arc`'s pointer, which `drop` takes back, and
    // the table's functions are for `Buffers`.
    unsafe { v8::new_rust_allocator(Arc::into_raw(buffers), TABLE) }
}
