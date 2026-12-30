//! Real low addresses for the generated projection, without a Wine runner.
use super::*;
use std::{mem::size_of, ptr};

struct Page(*mut u8);
impl Page {
    fn new() -> Self {
        let p = unsafe {
            libc::mmap(
                ptr::null_mut(),
                4096,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_PRIVATE | libc::MAP_ANONYMOUS | libc::MAP_32BIT,
                -1,
                0,
            )
        };
        assert_ne!(p, libc::MAP_FAILED);
        Self(p.cast())
    }
    fn snapshot(&self, value: Snapshot) -> *const Snapshot {
        assert!(size_of::<Snapshot>() <= 128);
        let p = self.0.cast::<Snapshot>();
        unsafe { p.write(value) };
        p
    }
    fn text(&self, bytes: &[u8]) -> Text {
        assert!(bytes.len() <= 1024);
        let p = unsafe { self.0.add(3072) };
        unsafe { ptr::copy_nonoverlapping(bytes.as_ptr(), p, bytes.len()) };
        Text {
            data: ConstPtr32::try_from_ptr(p).unwrap(),
            len: bytes.len() as u32,
        }
    }
    fn menu(&self, n: u32) -> *const Snapshot {
        assert!(128 + n as usize * size_of::<Row>() <= 3072);
        let text = self.text("你好\r\n世界".as_bytes());
        let first = unsafe { self.0.add(128).cast::<Row>() };
        for i in 0..n {
            unsafe {
                first.add(i as usize).write(Row {
                    text,
                    comment: Text::default(),
                    quality: i as f64 + 0.5,
                })
            };
        }
        self.snapshot(Snapshot {
            flags: abi::HAS_COMPOSITION | abi::HAS_MENU | abi::LAST_PAGE,
            preedit: text,
            preview: text,
            select_keys: text,
            length: 6,
            cursor: 2,
            start: 1,
            end: 4,
            page_size: 8,
            page: 3,
            highlight: 1,
            total: 45,
            count: n,
            items: ConstPtr32::try_from_ptr(first).unwrap(),
            ..Default::default()
        })
    }
}
impl Drop for Page {
    fn drop(&mut self) {
        assert_eq!(unsafe { libc::munmap(self.0.cast(), 4096) }, 0);
    }
}

#[test]
fn copied_menu_survives_unmap() {
    let page = Page::new();
    let rx = Receiver::new(abi::CONTEXT, &|| true);
    assert_eq!(unsafe { rx.observe(page.menu(5)) }, 1);
    drop(page);
    let (1, Some(Owned::Context(c))) = rx.finish(1) else {
        panic!()
    };
    assert_eq!(c.commit_text_preview, "你好\r\n世界");
    let comp = c.composition.unwrap();
    assert_eq!(
        (comp.length, comp.cursor_pos, comp.sel_start, comp.sel_end),
        (6, 2, 1, 4)
    );
    let menu = c.menu.unwrap();
    assert_eq!(
        (
            menu.page_size,
            menu.page_no,
            menu.highlighted_candidate_index,
            menu.num_candidates
        ),
        (8, 3, 1, 45)
    );
    assert!(menu.is_last_page);
    assert_eq!(menu.candidates.len(), 5);
    assert_eq!(menu.candidates[4].quality, 4.5);
    assert_eq!(menu.candidates[4].text, "你好\r\n世界");
}

#[test]
fn absent_empty_and_rejected_commit() {
    let page = Page::new();
    for input in [None, Some(""), Some("a\0你\r\n")] {
        let view = page.snapshot(Snapshot {
            flags: if input.is_some() { abi::HAS_COMMIT } else { 0 },
            commit: input.map(|s| page.text(s.as_bytes())).unwrap_or_default(),
            ..Default::default()
        });
        for accept in [false, true] {
            let f = || accept;
            let rx = Receiver::new(abi::COMMIT, &f);
            assert_eq!(unsafe { rx.observe(view) }, accept as i32);
            let status = if accept { 1 } else { i64::from(abi::REJECTED) };
            assert_eq!(
                rx.finish(status),
                (status, Some(Owned::Commit(input.map(str::to_owned))))
            );
        }
    }
}

#[test]
fn bad_dimensions_and_bad_utf8_never_reach_accept() {
    let page = Page::new();
    let rejects = |op, p| {
        let rx = Receiver::new(op, &|| panic!("accepted a broken view"));
        assert_eq!(unsafe { rx.observe(p) }, 0);
        assert_eq!(rx.finish(i64::from(abi::REJECTED)).1, None);
    };
    for addr in [0, 3, 0xffff_fff0] {
        rejects(abi::CONTEXT, ptr::without_provenance(addr));
    }
    for (addr, count) in [(0, 1), (1, 1), (0xffff_fff8, 1), (8, 4097), (8, u32::MAX)] {
        rejects(
            abi::CONTEXT,
            page.snapshot(Snapshot {
                flags: abi::HAS_MENU,
                items: ConstPtr32::from_addr(addr),
                count,
                ..Default::default()
            }),
        );
    }
    for commit in [
        Text::default(),
        page.text(&[0xff]),
        Text {
            data: ConstPtr32::from_addr(0xffff_fffe),
            len: 8,
        },
        Text {
            data: ConstPtr32::from_addr(1),
            len: 0x80000000,
        },
        Text {
            data: ConstPtr32::null(),
            len: 1,
        },
    ] {
        rejects(
            abi::COMMIT,
            page.snapshot(Snapshot {
                flags: abi::HAS_COMMIT,
                commit,
                ..Default::default()
            }),
        );
    }
    rejects(
        abi::COMMIT,
        page.snapshot(Snapshot {
            commit: page.text(b""),
            ..Default::default()
        }),
    );
}

#[test]
fn nested_bad_text_is_not_acknowledged() {
    let page = Page::new();
    let snapshot = page.menu(2);
    // Corrupt only the last row. The outer record and row array are valid.
    let last = unsafe { page.0.add(128).cast::<Row>().add(1) };
    unsafe {
        (*last).comment = Text {
            data: ConstPtr32::from_addr(0xffff_fffe),
            len: 8,
        };
    }
    let rx = Receiver::new(abi::CONTEXT, &|| panic!("accepted a broken row"));
    assert_eq!(unsafe { rx.observe(snapshot) }, 0);
    assert_eq!(rx.finish(i64::from(abi::REJECTED)).1, None);
}

#[test]
fn no_publication_after_terminal_status_or_false_success() {
    let page = Page::new();
    let p = page.menu(2);
    let fail = (i64::from(abi::TERMINAL), None);
    let rx = Receiver::new(abi::CONTEXT, &|| true);
    assert_eq!(unsafe { rx.observe(p) }, 1);
    assert_eq!(unsafe { rx.observe(p) }, 0);
    assert_eq!(rx.finish(i64::from(abi::TERMINAL)), fail);
    assert_eq!(Receiver::new(abi::CONTEXT, &|| true).finish(1), fail);
    let rx = Receiver::new(abi::CONTEXT, &|| false);
    assert_eq!(unsafe { rx.observe(p) }, 0);
    assert_eq!(rx.finish(1), fail);
}

#[test]
fn callback_requires_a_matching_scope_and_cannot_displace_it() {
    let page = Page::new();
    let view = page.menu(1);
    let mut byte = 0u8;
    let token = ptr::from_mut(&mut byte).cast();
    let active = || unsafe { observe(token, view) };
    assert_eq!(active(), abi::TERMINAL);
    let (status, value) = dispatch(abi::CONTEXT, &|| true, token, || {
        assert_eq!(unsafe { observe(ptr::null_mut(), view) }, abi::TERMINAL);
        assert_eq!(
            dispatch(abi::COMMIT, &|| true, token, || panic!("nested call")),
            (i64::from(abi::TERMINAL), None)
        );
        assert_eq!(active(), 1);
        assert_eq!(active(), 0);
        1
    });
    assert_eq!(status, 1);
    assert!(matches!(value, Some(Owned::Context(_))));
    assert_eq!(active(), abi::TERMINAL);
}

#[test]
fn callback_rejects_out_of_range_before_borrowing_or_accepting() {
    let mut byte = 0u8;
    let token = ptr::from_mut(&mut byte).cast();
    let page = Page::new();
    let valid = page.snapshot(Snapshot::default());
    for address in [0, 3, 0xffff_fff0, 0x1_0000_0000] {
        let rejected = i64::from(abi::REJECTED);
        let result = dispatch(abi::COMMIT, &|| panic!("invalid snapshot"), token, || {
            assert_eq!(
                unsafe { observe(token, ptr::without_provenance(address)) },
                0
            );
            // An invalid first attempt must still consume the one callback slot.
            assert_eq!(unsafe { observe(token, valid) }, 0);
            rejected
        });
        assert_eq!(result, (rejected, None));
    }
}

#[test]
fn callback_scope_is_cleared_on_unwind_in_the_test_runner() {
    let mut byte = 0u8;
    let token = ptr::from_mut(&mut byte).cast();
    let panic = std::panic::catch_unwind(|| {
        dispatch(abi::COMMIT, &|| true, token, || panic!("test only"));
    });
    assert!(panic.is_err());
    assert_eq!(unsafe { observe(token, ptr::null()) }, abi::TERMINAL);
}
