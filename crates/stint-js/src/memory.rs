//! What a page holds outside V8's heap: its document, its console, its
//! blobs. V8 has no idea of that, and so neither has its limit.
//!
//! An engine stays on one thread, and so does what its page makes. It is
//! enough, then, to count what each thread has allocated and not freed.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;

thread_local! {
    /// Bytes this thread allocated, less those it freed. Below zero on one
    /// that frees what others made.
    static HELD: Cell<isize> = const { Cell::new(0) };
}

/// The system's allocator, keeping count. A program that wants pages held to
/// their limit in full makes it its own:
///
/// ```
/// #[global_allocator]
/// static ALLOCATOR: stint_js::Counting = stint_js::Counting;
/// ```
pub struct Counting;

/// Bytes the current thread holds, if the program uses [`Counting`].
pub(crate) fn held() -> isize {
    HELD.try_with(Cell::get).unwrap_or(0)
}

fn count(bytes: isize) {
    // A thread on its way out may free after its counter is gone.
    let _ = HELD.try_with(|held| held.set(held.get().wrapping_add(bytes)));
}

// SAFETY: every call goes to the system's allocator as it came. Counting
// allocates nothing: the counter is made in place and has no destructor.
#[allow(unsafe_code)]
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's promises are passed on.
        let data = unsafe { System.alloc(layout) };
        if !data.is_null() {
            count(layout.size() as isize);
        }
        data
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: as above.
        let data = unsafe { System.alloc_zeroed(layout) };
        if !data.is_null() {
            count(layout.size() as isize);
        }
        data
    }

    unsafe fn dealloc(&self, data: *mut u8, layout: Layout) {
        // SAFETY: as above.
        unsafe { System.dealloc(data, layout) };
        count(-(layout.size() as isize));
    }

    unsafe fn realloc(&self, data: *mut u8, layout: Layout, size: usize) -> *mut u8 {
        // SAFETY: as above.
        let moved = unsafe { System.realloc(data, layout, size) };
        if !moved.is_null() {
            count(size as isize - layout.size() as isize);
        }
        moved
    }
}
