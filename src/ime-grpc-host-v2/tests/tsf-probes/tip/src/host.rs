//! Single-STA control. Keep the owner alive across all nested callbacks.
use super::*;
use std::cell::{Cell, RefCell};
use w::TF_PRESERVEDKEY as Preserved;
#[path = "candidates.rs"]
mod candidates;
#[path = "delegate.rs"]
mod delegate;
#[path = "ui.rs"]
mod ui;
use delegate::{Delegates, COMPARTMENTS, SOURCE};
use std::rc::Rc;
use w::com::{self, Interface};
const UNKNOWN: u128 = 0x00000000_0000_0000_c000_000000000046;
const TM: u128 = 0xaa80e801_2021_11d2_93e0_0060b067b86e;
const NOT_IMPL: i32 = 0x80004001u32 as i32;
fn value(g: &GUID) -> u128 {
    ((g.data1 as u128) << 96)
        | ((g.data2 as u128) << 80)
        | ((g.data3 as u128) << 64)
        | u64::from_be_bytes(g.data4) as u128
}

#[path = "menu.rs"]
mod menu;
#[path = "ui_less.rs"]
mod ui_less;

macro_rules! stubs {($($name:ident($($arg:ty),*);)*)=>{$(
 #[winelib::callback] unsafe fn $name(_:Obj,$(_:$arg),*)->i32{eprintln!("unused {}",stringify!($name));NOT_IMPL}
)*};}
#[path = "editor.rs"]
mod editor;
unsafe fn discard(slot: &Cell<Obj>) {
    let old = slot.replace(ptr::null_mut());
    if !old.is_null() {
        w::IUnknown_Release(old);
    }
}
unsafe fn save(slot: &Cell<Obj>, sink: Obj) -> i32 {
    if sink.is_null() {
        return 0x80070057u32 as i32;
    }
    w::IUnknown_AddRef(sink);
    discard(slot);
    slot.set(sink);
    0
}

macro_rules! unused {
    ($($method:ident($($arg:ty),*);)*) => {$(
        unsafe fn $method(&self, $(_: $arg),*) -> i32 {
            eprintln!("unused {}", stringify!($method));
            NOT_IMPL
        }
    )*};
}
#[path = "control.rs"]
mod control;
#[path = "thread_mgr_wrap.rs"]
mod thread_mgr_wrap;
use thread_mgr_wrap::{ComThreadMgr as Host, TsfHostState};

impl com::ITfSourceSingle_Impl for Host {
    unsafe fn AdviseSingleSink(&self, _: u32, id: *const GUID, sink: Obj) -> i32 {
        eprintln!("TIP single {:032x}", value(&*id));
        save(&self.provider, sink)
    }
    unsafe fn UnadviseSingleSink(&self, _: u32, _: *const GUID) -> i32 {
        discard(&self.provider);
        0
    }
}
unsafe fn pump() {
    let mut m = mem::new(w::MSG::default()).unwrap();
    for _ in 0..128 {
        if w::PeekMessageW(&mut *m, Window::default(), 0, 0, 1) == 0 {
            break;
        }
        w::TranslateMessage(&*m);
        w::DispatchMessageW(&*m);
    }
}
// Port of session/keystroke.rs: refuse to dispatch after document focus loss.
unsafe fn focused_keys(
    manager: &com::ITfThreadMgrEx,
    doc: &com::ITfDocumentMgr,
) -> Option<com::ITfKeystrokeMgr> {
    let ks = manager.cast().ok()?;
    let current = manager.GetFocus().ok()?;
    candidates::same_document(&current, doc).ok()?.then_some(ks)
}
unsafe fn keys(
    manager: &com::ITfThreadMgrEx,
    doc: &com::ITfDocumentMgr,
    editor: Option<&editor::Editor>,
    input: &str,
    mode: &str,
    ui: Option<&ui::Ui>,
) {
    const PAGE_DOWN: u8 = 0x22;
    let mut last: Option<menu::Menu> = None;
    let mut pages = menu::PageState::default();
    let mut seq = input.as_bytes().to_vec();
    if mode == "next" {
        seq.push(PAGE_DOWN);
    }
    seq.push(if mode == "second" { b'2' } else { b' ' });
    for (i, key) in seq.into_iter().enumerate() {
        pump();
        let vk = key.to_ascii_uppercase() as usize;
        let extended_bit = if key == PAGE_DOWN { 1 << 24 } else { 0 };
        let lp = 1 | extended_bit | ((w::MapVirtualKeyW(vk as u32, 0) as isize) << 16);
        // Keep the raw control's HRESULT/value trace for cross-build comparisons.
        let status = |result: com::Result<i32>| result.err().unwrap_or(0);
        let ks = focused_keys(manager, doc).expect("document lost focus");
        let test = ks.TestKeyDown(vk, lp);
        let down = test.is_ok_and(|t| t != 0).then(|| ks.KeyDown(vk, lp));
        eprintln!(
            "KEY vk={vk:#x} test={:#x}/{} down={:x?}/{}",
            status(test),
            test.unwrap_or_default(),
            down.map(status),
            down.and_then(Result::ok).unwrap_or_default()
        );
        assert_eq!((test, down), (Ok(1), Some(Ok(1))));
        let up = (lp as u32 | 0xc0000000) as i32 as isize;
        let ks = focused_keys(manager, doc).expect("document lost focus before key up");
        let test_up = ks.TestKeyUp(vk, up);
        let wants_up = test_up.unwrap();
        let delivered = (wants_up != 0).then(|| ks.KeyUp(vk, up));
        eprintln!(
            "UP vk={vk:#x} lp={up} test={:#x}/{wants_up} delivered={:?}",
            status(test_up),
            delivered.map(status)
        );
        delivered.transpose().unwrap();
        pump();
        let Some(ed) = editor else { continue };
        if i < input.len() || key == PAGE_DOWN {
            let prefix = &input[..(i + 1).min(input.len())];
            assert_eq!(ed.text(), prefix);
            assert!(ed.committed.borrow().is_none());
            if let Some(ui) = ui {
                let revision = ui.revision.get();
                let mut viewport = candidates::snapshot(manager, doc, prefix);
                assert_eq!(ui.revision.get(), revision, "viewport changed during read");
                assert_eq!(viewport.page_no, 0);
                if key == PAGE_DOWN {
                    let before = last.as_ref().unwrap();
                    assert_ne!(before.candidates, viewport.candidates, "unchanged viewport");
                    pages.observe(xkeysym::key::Next, before, &viewport);
                    pages.apply(&mut viewport);
                    eprintln!(
                        "PORT page raw=0 observed={} size={}",
                        viewport.page_no, viewport.page_size
                    );
                    assert_eq!(viewport.page_no, 1);
                } else {
                    pages = Default::default();
                }
                last = Some(viewport);
            }
            continue;
        }
        let text = ed.text();
        assert_eq!(ed.committed.borrow().as_ref(), Some(&text));
        if let Some(viewport) = &last {
            let index = if key == b'2' {
                1
            } else {
                viewport.highlighted_candidate_index as usize
            };
            assert_eq!(text, viewport.candidates[index].text);
            eprintln!("CAND committed index={index} text={text:?}");
        }
        if !matches!(mode, "next" | "second") {
            assert_eq!(
                text,
                match input {
                    "nihao" => "你好",
                    "shijie" => "世界",
                    _ => unreachable!(),
                }
            );
        }
        if let Some(ui) = ui {
            assert!(ui.is_empty(), "element survived commit");
        }
    }
}
pub(super) unsafe fn exercise(tm: Obj, mode: &str, input: &str) -> i32 {
    control::check();
    let editable = mode != "host";
    let check_ui = !matches!(mode, "host" | "editor");
    let local_layout = check_ui && mode != "native-layout";
    let destroyed = Rc::new(Cell::new(false));
    let mut builder = com::Builder::new(Host {
        state: TsfHostState::new(com::ITfThreadMgrEx::from_borrowed(tm).unwrap()).unwrap(),
        subscriptions: delegate::Subscriptions::default(),
        provider: Cell::default(),
        destroyed: destroyed.clone(),
    })
    .unwrap();
    // Text-only controls must not acquire a UI manager.
    if check_ui {
        builder.add::<com::ITfUIElementMgr>().unwrap();
    }
    assert_eq!(
        builder.add::<com::ITfKeystrokeMgr>(),
        Err(0x80070057u32 as i32)
    );
    let h = builder.build().unwrap();
    control::registry(&h.state.inner_tm);
    let ed = editor::Editor::new(local_layout);
    let this = h.as_raw();
    let parent = qi(this, TM).unwrap();
    assert_eq!(parent, this);
    w::IUnknown_Release(parent);
    let missing = mem::new(guid(0)).unwrap();
    let mut output_slot = mem::new(winelib::abi::<Slot, _>(this)).unwrap();
    assert_eq!(
        w::IUnknown_QueryInterface(this, &*missing, &mut *output_slot),
        0x80004002u32 as i32
    );
    assert!(unpack(*output_slot).is_null());
    assert_eq!(h.cast::<com::ITfUIElementMgr>().is_ok(), check_ui);
    // Exercise the same typed owner against distinct Rust interface faces.
    {
        use w::com::{ITfCandidateListUIElement, ITfKeystrokeMgr, IUnknown, Interface};
        let manager = IUnknown::from_borrowed(this).unwrap();
        assert_eq!(h.reference_count(), 2);
        let keys = manager.cast::<ITfKeystrokeMgr>().unwrap();
        assert_ne!(keys.as_raw(), manager.as_raw());
        assert_eq!(h.reference_count(), 3);
        let retained = keys.clone();
        assert_eq!(h.reference_count(), 4);
        drop(keys);
        assert_eq!(h.reference_count(), 3);
        assert_eq!(
            retained.cast::<IUnknown>().unwrap().as_raw(),
            manager.as_raw()
        );
        assert_eq!(
            retained.cast::<ITfCandidateListUIElement>().err(),
            Some(0x80004002u32 as i32)
        );
        assert_eq!(h.reference_count(), 3);
    }
    assert_eq!(h.reference_count(), 1);
    eprintln!("TIP projection QI=distinct clone=balanced unsupported=E_NOINTERFACE refs=1");
    let (activation, client) = ui_less::Activation::start(h.cast().unwrap(), check_ui).unwrap();
    assert_eq!(h.state.client_id.get(), Some(client));
    let manager = &activation.manager;
    let tip = load_tip(client);
    let extended = check_ui && mode != "plain-ui";
    let hr = if extended {
        let ex = qi(tip, 0x6e4e2102_f9cd_433d_b496_303ce03a6507).unwrap();
        // TF_TMAE_UIELEMENTENABLEDONLY, without COMLESS for a registered class.
        let result = w::ITfTextInputProcessorEx_ActivateEx(ex, this, client, 4);
        w::IUnknown_Release(ex);
        result
    } else {
        w::ITfTextInputProcessor_Activate(tip, this, client)
    };
    eprintln!(
        "TIP proxy extended={extended} activation={hr:#x} refs={}",
        h.reference_count()
    );
    assert_eq!(hr, 0);
    {
        let doc = manager.CreateDocumentMgr().unwrap();
        let mut cookie = mem::new(0u32).unwrap();
        let ctx = output(|p| {
            w::ITfDocumentMgr_CreateContext(
                doc.as_raw(),
                client,
                0,
                ptr::null_mut(),
                p,
                &mut *cookie,
            )
        })
        .unwrap();
        assert_eq!(w::ITfDocumentMgr_Push(doc.as_raw(), ctx), 0);
        // Focus and key delivery must refer to the same document and context.
        let (focus, target) = if editable {
            (
                com::ITfDocumentMgr::from_borrowed(ed.document()).unwrap(),
                ed.context(ctx),
            )
        } else {
            (doc.clone(), ctx)
        };
        let ks = manager.cast::<com::ITfKeystrokeMgr>().unwrap();
        // The real TIP registered a sink, but there is no active document yet.
        assert_eq!(ks.TestKeyDown(0x4e, 1), Ok(0));
        assert_eq!(h.state.fallback.get(), 1);
        h.state
            .set_active_context(Some(com::ITfContext::from_borrowed(target).unwrap()));
        manager.SetFocus(Some(&focus)).unwrap();
        if editable {
            assert!(focused_keys(manager, &doc).is_none());
            eprintln!("PORT foreign_focus=refused");
        }
        let mut foreground = mem::new(guid(0)).unwrap();
        assert_eq!(
            w::ITfKeystrokeMgr_GetForeground(ks.as_raw(), &mut *foreground),
            0
        );
        assert_eq!(value(&foreground), CLSID_SERVICE);
        pump();
        keys(
            manager,
            &focus,
            editable.then_some(&*ed),
            input,
            mode,
            local_layout.then_some(&h.state.ui),
        );
        eprintln!(
            "TEXT final={:?} committed={:?}",
            ed.text(),
            ed.committed.borrow()
        );
        activation.trace.teardown.set(true);
        manager.SetFocus(None).unwrap();
        assert!(focused_keys(manager, &focus).is_none());
        h.state.set_active_context(None);
        let routed = h.state.routed.get();
        let fallback = h.state.fallback.get();
        assert_eq!(fallback, 1);
        assert_eq!(
            routed,
            3 * (input.len() as u32 + 1 + u32::from(mode == "next"))
        );
        eprintln!("PORT dispatch routed={routed} fallback={fallback} lost_focus=refused");
        drop(focus);
        assert_eq!(w::ITfDocumentMgr_Pop(doc.as_raw(), 1), 0);
        let hr = w::ITfTextInputProcessor_Deactivate(tip);
        eprintln!("TIP proxy Deactivate={hr:#x}");
        assert_eq!(hr, 0);
        assert!(h.provider.get().is_null());
        ed.detach();
        w::IUnknown_Release(ctx);
        drop(doc);
    }
    let ui_ok = activation.trace.complete() && h.state.ui.is_empty();
    w::IUnknown_Release(tip);
    drop(activation);
    h.state.check();
    eprintln!("TIP final refs={}", h.reference_count());
    assert_eq!(h.reference_count(), 1);
    h.subscriptions.check();
    ed.check_refs();
    eprintln!("TIP subscriptions=0 local-refs=balanced");
    let last = h.cast::<com::ITfKeystrokeMgr>().unwrap();
    drop(h);
    assert!(!destroyed.get());
    assert_eq!(last.cast::<com::IUnknown>().unwrap().as_raw(), this);
    drop(last);
    assert!(destroyed.get());
    eprintln!("TIP implement inherited=ok duplicate=rejected missing=null secondary=alive final=destroyed");
    if check_ui && !ui_ok {
        eprintln!("UI FAIL: incomplete Begin/Update/End sequence");
        return 2;
    }
    0
}
