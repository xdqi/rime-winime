//! Check document identity, registration lifetime and absence of keyboard replay.
use super::*;

#[winelib::implement(com::ITfThreadMgrEventSink, com::ITfKeyEventSink, com::ITfLangBarItem)]
#[derive(Default)]
struct Monitor {
    events: RefCell<Vec<(&'static str, Obj)>>,
    keys: Cell<usize>,
}
impl com::ITfThreadMgrEventSink_Impl for Monitor {
    unsafe fn OnInitDocumentMgr(&self, doc: Obj) -> i32 {
        self.events.borrow_mut().push(("init", doc));
        0
    }
    unsafe fn OnPushContext(&self, ctx: Obj) -> i32 {
        self.events.borrow_mut().push(("push", ctx));
        0
    }
    unsafe fn OnSetFocus(&self, doc: Obj, old: Obj) -> i32 {
        self.events.borrow_mut().push(if doc.is_null() {
            ("blur", old)
        } else {
            ("focus", doc)
        });
        0
    }
    unsafe fn OnPopContext(&self, ctx: Obj) -> i32 {
        self.events.borrow_mut().push(("pop", ctx));
        0
    }
    unsafe fn OnUninitDocumentMgr(&self, doc: Obj) -> i32 {
        self.events.borrow_mut().push(("uninit", doc));
        0
    }
}
macro_rules! observe_keys {
    ($($name:ident),*) => {$(
        fn $name(&self, _: Option<&com::ITfContext>, _: usize, _: isize) -> com::Result<i32> {
            self.keys.set(self.keys.get()+1);
            Ok(1)
        }
    )*};
}
impl com::ITfKeyEventSink_Impl for Monitor {
    fn OnSetFocus(&self, _: bool) -> com::Result<()> {
        Ok(())
    }
    observe_keys!(OnTestKeyDown, OnTestKeyUp, OnKeyDown, OnKeyUp);
    unused! {OnPreservedKey(Obj, *const GUID, *mut i32);}
}
const ITEM: u128 = 0x11223344_abcd_abcd_abcd_123456789abc;
impl com::ITfLangBarItem_Impl for Monitor {
    unsafe fn GetInfo(&self, info: *mut w::TF_LANGBARITEMINFO) -> i32 {
        *info = w::TF_LANGBARITEMINFO {
            guidItem: guid(ITEM),
            ..Default::default()
        };
        0
    }
    unused! { GetStatus(*mut u32); Show(i32); GetTooltipString(Out); }
}
unsafe fn bar(host: &com::ComObject<Host>, item: com::ITfLangBarItem) -> com::Result<()> {
    let mgr = host.cast::<com::ITfLangBarItemMgr>()?;
    let raw = mgr.as_raw();
    let id = mem::new(guid(ITEM)).map_err(|_| OOM)?;
    ok(w::ITfLangBarItemMgr_AddItem(raw, item.as_raw()))?;
    let found =
        com::ITfLangBarItem::from_raw(output(|out| w::ITfLangBarItemMgr_GetItem(raw, &*id, out))?)?;
    assert_eq!(found.as_raw(), item.as_raw());
    let iter = com::IEnumTfLangBarItems::from_raw(output(|out| {
        w::ITfLangBarItemMgr_EnumItems(raw, out)
    })?)?;
    ok(w::ITfLangBarItemMgr_RemoveItem(raw, item.as_raw()))?;
    let mut n = mem::new(u32::MAX).map_err(|_| OOM)?;
    ok(w::ITfLangBarItemMgr_GetItemNum(raw, &mut *n))?;
    assert_eq!(*n, 0);
    let saved = com::ITfLangBarItem::from_raw(output(|out| {
        w::IEnumTfLangBarItems_Next(iter.as_raw(), 1, out, &mut *n)
    })?)?;
    assert_eq!(*n, 1);
    assert_eq!(saved.as_raw(), item.as_raw());
    Ok(())
}

pub(super) unsafe fn check() -> com::Result<()> {
    ok(w::CoInitializeEx(ptr::null_mut(), 2))?;
    let apartment = Apartment;
    let mut builder = com::Builder::new(Host {
        state: TsfHostState::new(create(CLSID_TM)?, 1)?,
        subscriptions: Default::default(),
        singles: Default::default(),
    })?;
    builder.add::<com::ITfUIElementMgr>()?;
    let host = builder.build()?;
    let activation = ui_less::Activation::start(host.cast()?, true)?;
    let client = activation.client;
    let editor = editor::Editor::new(host.state.ui.activity.clone(), 1, false);
    let doc = editor.document();
    let ctx = editor.context_face();
    let mut session = Session {
        host,
        profile: None,
        activation: Some(activation),
        tip: None,
        _factories: api::select_abi! {
            win32 => (),
            win64 => None,
        },
        native: None,
        focused: false,
        reusable: false,
        release_pending: false,
        editor,
        paste: None,
        readiness: Some(Default::default()),
        pages: Default::default(),
        pending: None,
        _apartment: apartment,
    };
    let monitor = Monitor::default().into_com()?;
    bar(&session.host, monitor.cast()?)?;
    api::on_win64! {
        langbar::system_menu::check(&session.host)?;
    }
    let keys = session.manager().cast::<com::ITfKeystrokeMgr>()?;
    keys.AdviseKeyEventSink(client, Some(&monitor.cast()?), true)?;
    let id = mem::new(guid(ITEM)).map_err(|_| OOM)?;
    let key = mem::new(Preserved {
        uVKey: 0x7b,   // VK_F12
        uModifiers: 2, // TF_MOD_CONTROL
    })
    .map_err(|_| OOM)?;
    let name = mem::wstr("test").map_err(|_| OOM)?;
    ok(w::ITfKeystrokeMgr_PreserveKey(
        keys.as_raw(),
        client,
        &*id,
        &*key,
        name.as_ptr(),
        4,
    ))?;
    ok(w::ITfKeystrokeMgr_UnpreserveKey(keys.as_raw(), &*id, &*key))?;
    let source = session.manager().cast::<com::ITfSource>()?;
    let mut cookie = mem::new(0u32).map_err(|_| OOM)?;
    let iid = mem::new(com::ITfThreadMgrEventSink::IID).map_err(|_| OOM)?;
    ok(w::ITfSource_AdviseSink(
        source.as_raw(),
        &*iid,
        monitor.as_raw(),
        &mut *cookie,
    ))?;
    session.attach(client, false)?;
    behavior::exercise(&mut session)?;
    assert_eq!(monitor.keys.get(), 0);
    assert!(session.detach_document());
    assert_eq!(
        *monitor.events.borrow(),
        [
            ("init", doc),
            ("push", ctx),
            ("focus", doc),
            ("blur", doc),
            ("pop", ctx),
            ("uninit", doc)
        ]
    );
    ok(w::ITfSource_UnadviseSink(source.as_raw(), *cookie))?;
    keys.UnadviseKeyEventSink(client)?;
    Ok(())
}
