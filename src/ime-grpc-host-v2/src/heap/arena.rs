//! Exclusive mimalloc storage. Only payload starts marked live may be inspected.
//! Callers serialize a mutation against all other uses of the same pointer.
use super::{fatal, GetLastError, SetLastError, TlsGetValue, TlsSetValue, P};
use std::ptr::{self, null_mut};
use std::sync::atomic::{AtomicU32, Ordering::*};

extern "C" {
    fn mi_version() -> i32;
    fn mi_malloc(n: usize) -> P;
    fn mi_reserve_os_memory_ex(
        n: usize,
        commit: bool,
        large: bool,
        exclusive: bool,
        id: *mut P,
    ) -> i32;
    fn mi_arena_area(id: P, len: *mut usize) -> P;
    fn mi_heap_new_in_arena(id: P) -> P;
    fn mi_heap_malloc_aligned(heap: P, size: usize, alignment: usize) -> P;
    fn mi_usable_size(p: P) -> usize;
    fn mi_free(p: P);
    fn mi_thread_done();
}
extern "system" {
    fn TlsAlloc() -> u32;
}

const SPACE: usize = 32 << 20;
const ALIGN: usize = 16;
static LIVE: [AtomicU32; SPACE / ALIGN / 32] = [const { AtomicU32::new(0) }; SPACE / ALIGN / 32];

#[derive(Clone, Copy)]
#[repr(C, align(16))]
struct Header {
    owner: usize,
    len: usize,
}
const _: () = assert!(size_of::<Header>() == ALIGN);

pub(super) struct Arena {
    base: usize,
    id: usize,
    pub(super) guard: u32,
    heap: u32,
}

impl Arena {
    pub(super) unsafe fn new() -> Option<Self> {
        if mi_version() != 301 {
            return None;
        }
        let warm = mi_malloc(16);
        if warm.is_null() {
            return None;
        }
        mi_free(warm);
        let (guard, heap) = (TlsAlloc(), TlsAlloc());
        // Expansion slots can themselves allocate on first use.
        if guard >= 64 || heap >= 64 {
            return None;
        }
        let mut id = null_mut();
        if mi_reserve_os_memory_ex(SPACE, false, false, true, &mut id) != 0 || id.is_null() {
            return None;
        }
        let mut len = 0;
        let base = mi_arena_area(id, &mut len) as usize;
        if len != SPACE || base == 0 || !base.is_multiple_of(ALIGN) {
            return None;
        }
        base.checked_add(SPACE)?;
        let storage = Self {
            base,
            id: id as usize,
            guard,
            heap,
        };
        // A successful reservation alone does not prove that exclusive
        // thread heaps can return usable storage from the requested range.
        let probe = storage.take(null_mut(), 16);
        if probe.is_null() {
            return None;
        }
        mi_free(probe.cast::<Header>().sub(1).cast());
        Some(storage)
    }

    // Wine allocates before initializing the PE thread-local storage vector.
    // A null guard means not attached, nested, or already detaching. Only the
    // owner and threads past DLL_THREAD_ATTACH may enter mi_heap_new_in_arena.
    pub(super) unsafe fn attach(&self) {
        if TlsSetValue(self.guard, ptr::dangling_mut::<u8>().cast()) == 0 {
            fatal();
        }
    }

    pub(super) fn contains(&self, p: P) -> bool {
        (p as usize).wrapping_sub(self.base) < SPACE
    }

    fn bit(&self, p: P) -> Option<(&'static AtomicU32, u32)> {
        let offset = (p as usize).wrapping_sub(self.base);
        if !(ALIGN..SPACE).contains(&offset) || !offset.is_multiple_of(ALIGN) {
            return None;
        }
        let index = offset / ALIGN;
        Some((&LIVE[index / 32], 1 << (index % 32)))
    }

    unsafe fn publish(&self, p: P) {
        let Some((word, mask)) = self.bit(p) else {
            fatal()
        };
        if word.fetch_or(mask, Release) & mask != 0 {
            fatal()
        }
    }

    // Return an unpublished block. Never let a non-arena result escape.
    unsafe fn take(&self, h: P, len: usize) -> P {
        if len > SPACE - ALIGN {
            return null_mut();
        }
        let mut local = TlsGetValue(self.heap);
        if local.is_null() {
            local = mi_heap_new_in_arena(self.id as P);
            if local.is_null() {
                return null_mut();
            }
            if TlsSetValue(self.heap, local) == 0 {
                fatal()
            }
        }
        let m = mi_heap_malloc_aligned(local, len + ALIGN, ALIGN).cast::<Header>();
        if m.is_null() {
            return null_mut();
        }
        if (m as usize).wrapping_sub(self.base) > SPACE - ALIGN - len || !m.is_aligned() {
            mi_free(m.cast());
            return null_mut();
        }
        m.write(Header {
            owner: h as usize,
            len,
        });
        m.add(1).cast()
    }

    pub(super) unsafe fn allocate(&self, h: P, len: usize, zero: bool) -> P {
        let p = self.take(h, len);
        if !p.is_null() {
            if zero {
                ptr::write_bytes(p.cast::<u8>(), 0, len);
            }
            self.publish(p);
        }
        p
    }

    // A read does not temporarily hide a block from another reader. A bit is
    // not a lifetime pin, nor a generation counter after address reuse.
    unsafe fn check(&self, h: P, p: P, claim: bool) -> Option<usize> {
        let (word, mask) = self.bit(p)?;
        let bits = if claim {
            word.fetch_and(!mask, Acquire)
        } else {
            word.load(Acquire)
        };
        if bits & mask == 0 {
            return None;
        }
        let m = p.cast::<Header>().sub(1);
        let header = m.read();
        if header.owner != h as usize
            || header.len > SPACE - (p as usize - self.base)
            || header.len.checked_add(ALIGN)? > mi_usable_size(m.cast())
        {
            if claim {
                self.publish(p);
            }
            return None;
        }
        Some(header.len)
    }

    pub(super) unsafe fn size(&self, h: P, p: P) -> Option<usize> {
        self.check(h, p, false)
    }
    pub(super) unsafe fn free(&self, h: P, p: P) -> bool {
        if self.check(h, p, true).is_none() {
            return false;
        }
        mi_free(p.cast::<Header>().sub(1).cast());
        true
    }

    pub(super) unsafe fn resize(&self, h: P, p: P, len: usize, flags: u32, allow_new: bool) -> P {
        let Some(old) = self.check(h, p, true) else {
            return null_mut();
        };
        let m = p.cast::<Header>().sub(1);
        let zero = flags & super::ZERO != 0;
        let q = if len <= mi_usable_size(m.cast()) - ALIGN {
            (*m).len = len;
            p
        } else if flags & super::IN_PLACE != 0 {
            null_mut()
        } else {
            let dest = if allow_new {
                self.take(h, len)
            } else {
                null_mut()
            };
            if dest.is_null() {
                super::hooks().alloc.call(h, flags & !super::IN_PLACE, len)
            } else {
                dest
            }
        };
        if q.is_null() {
            self.publish(p);
            return q;
        }
        if q != p {
            ptr::copy_nonoverlapping(p.cast::<u8>(), q.cast::<u8>(), old.min(len));
        }
        if self.contains(q) && zero && len > old {
            ptr::write_bytes(q.cast::<u8>().add(old), 0, len - old);
        }
        if self.contains(q) {
            self.publish(q);
        }
        if q != p {
            mi_free(m.cast());
        }
        q
    }

    // Iteration requires the registry exclusively: no concurrent publisher,
    // claimant or reader can invalidate the current header. Walk resumes just
    // after the supplied live cursor rather than rescanning from the start.
    pub(super) unsafe fn blocks(&self, h: P, after: P) -> impl Iterator<Item = P> + '_ {
        let start = if after.is_null() {
            0
        } else {
            (after as usize - self.base) / ALIGN + 1
        };
        LIVE.iter()
            .enumerate()
            .skip(start / 32)
            .flat_map(move |(i, word)| {
                let mut bits = word.load(Acquire);
                if i == start / 32 {
                    bits &= u32::MAX << (start % 32);
                }
                std::iter::from_fn(move || {
                    if bits == 0 {
                        return None;
                    }
                    let index = i * 32 + bits.trailing_zeros() as usize;
                    bits &= bits - 1;
                    Some((self.base + index * ALIGN) as P)
                })
            })
            .filter(move |p| p.cast::<Header>().sub(1).read().owner == h as usize)
    }
    pub(super) unsafe fn reclaim(&self, h: P) {
        for p in self.blocks(h, null_mut()) {
            if !self.free(h, p) {
                fatal();
            }
        }
    }
}

// The GNU target ignores mimalloc 3.0.1's MSVC TLS section pragmas. Abandon
// this thread's heaps, never destroy outstanding cross-thread allocations.
#[used]
#[link_section = ".CRT$XLY"]
static THREAD: unsafe extern "system" fn(P, u32, P) = thread_event;
unsafe extern "system" fn thread_event(_: P, reason: u32, _: P) {
    let Some(t) = super::HOOKS.get() else { return };
    let err = GetLastError();
    let a = &t.arena;
    match reason {
        2 => a.attach(),
        3 => {
            TlsSetValue(a.guard, null_mut());
            TlsSetValue(a.heap, null_mut());
            // Backing heap creation can precede a failed arena heap creation.
            mi_thread_done();
        }
        _ => {}
    }
    SetLastError(err);
}
