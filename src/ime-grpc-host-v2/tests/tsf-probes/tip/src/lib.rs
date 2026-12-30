//! Isolated, single-STA vendor TIP experiment. No provider or snapshot ABI.
use std::{ffi::c_void, ptr};
use w::{mem, GUID};
mod host;
#[cfg(not(winelib_target = "wow64"))]
#[allow(
    non_snake_case,
    non_camel_case_types,
    non_upper_case_globals,
    dead_code,
    clippy::upper_case_acronyms,
    clippy::type_complexity
)]
mod w {
    include!(concat!(env!("OUT_DIR"), "/bindings.rs"));
}
mod abi;
use abi::*;
type Obj = *mut c_void;
type Out = *mut Slot;
fn guid(value: u128) -> GUID {
    let bytes = value.to_be_bytes();
    GUID {
        data1: (value >> 96) as u32,
        data2: (value >> 80) as u16,
        data3: (value >> 64) as u16,
        data4: bytes[8..].try_into().unwrap(),
    }
}
const CLSID_TM: u128 = 0x529a9e6b_6587_4f23_ab9e_9c7d683e3c50;
const TM_EX: u128 = 0x3e90ade3_7594_4cb0_bb58_69628f5f458c;
const TIP: u128 = 0xaa80e7f7_2021_11d2_93e0_0060b067b86e;
const CLSID_SERVICE: u128 = 0xe7ea138e_69f8_11d7_a6ea_00065b844310;
const KEYS: u128 = 0xaa80e7f0_2021_11d2_93e0_0060b067b86e;
const KEY_SINK: u128 = 0xaa80e7f5_2021_11d2_93e0_0060b067b86e;
fn output(f: impl FnOnce(Out) -> i32) -> Result<Obj, i32> {
    let mut p = mem::new(Slot::default()).unwrap();
    let hr = f(&mut *p);
    if hr == 0 && !unpack(*p).is_null() {
        Ok(unpack(*p))
    } else {
        Err(hr)
    }
}
unsafe fn qi(o: Obj, iid: u128) -> Result<Obj, i32> {
    let id = mem::new(guid(iid)).unwrap();
    output(|p| w::IUnknown_QueryInterface(o, &*id, p))
}
unsafe fn create(clsid: u128, iid: u128) -> Obj {
    let cls = mem::new(guid(clsid)).unwrap();
    let id = mem::new(guid(iid)).unwrap();
    output(|p| w::CoCreateInstance(&*cls, ptr::null_mut(), 1, &*id, p))
        .unwrap_or_else(|hr| panic!("CoCreate {clsid:x}: {hr:#x}"))
}
unsafe fn load_tip(client: u32) -> Obj {
    eprintln!(
        "TIP manager tid={} client={}",
        w::GetCurrentThreadId(),
        client
    );
    let tip = create(CLSID_SERVICE, TIP);
    let maps = std::fs::read_to_string("/proc/self/maps")
        .unwrap()
        .to_lowercase();
    assert!(!maps.contains("ime_companion.dll"));
    let image = if winelib::WINELIB_TARGET == "wow64" {
        "/windows/syswow64/sogoutsf.ime"
    } else {
        "/windows/system32/sogoutsf.ime"
    };
    eprintln!(
        "TIP backend={} slot={} bytes",
        winelib::WINELIB_TARGET,
        size_of::<Slot>()
    );
    eprintln!(
        "TIP image {}",
        maps.lines()
            .find(|s| s.ends_with(image))
            .expect("missing service mapping")
    );
    tip
}
unsafe fn probe() -> i32 {
    let tm = create(CLSID_TM, TM_EX);
    let mode = std::env::var("TIP_MODE").unwrap();
    let input = std::env::var("TIP_KEYS").unwrap();
    assert!(matches!(input.as_str(), "nihao" | "shijie"));
    assert!(matches!(
        mode.as_str(),
        "stock" | "host" | "editor" | "plain-ui" | "extended" | "native-layout" | "next" | "second"
    ));
    let suffix = match mode.as_str() {
        "next" => "PageDown+Space",
        "second" => "2",
        _ => "Space",
    };
    eprintln!("TIP mode={mode} input={input}+{suffix}");
    let status = if mode != "stock" {
        host::exercise(tm, &mode, &input)
    } else {
        let mut client = mem::new(0u32).unwrap();
        assert_eq!(w::ITfThreadMgrEx_ActivateEx(tm, &mut *client, 4), 0);
        let tip = load_tip(*client);
        let keys = qi(tm, KEYS).unwrap();
        let active = w::ITfTextInputProcessor_Activate(tip, tm, *client);
        eprintln!("TIP Activate={active:#x}");
        let sink = qi(tip, KEY_SINK);
        eprintln!("TIP QI(key sink)={sink:x?}");
        if let Ok(o) = sink {
            w::IUnknown_Release(o);
        }
        let mut eaten = mem::new(-1i32).unwrap();
        for key in input.bytes().chain(std::iter::once(b' ')) {
            let vk = key.to_ascii_uppercase() as usize;
            let lp = 1 | ((w::MapVirtualKeyW(vk as u32, 0) as isize) << 16);
            *eaten = -1;
            let test = w::ITfKeystrokeMgr_TestKeyDown(keys, vk, lp, &mut *eaten);
            let t = *eaten;
            *eaten = -1;
            let down = w::ITfKeystrokeMgr_KeyDown(keys, vk, lp, &mut *eaten);
            assert_eq!((test, t, down), (0, 0, 0x80004001u32 as i32));
            eprintln!(
                "TIP manager vk={vk:#x} test={test:#x}/{t} down={down:#x}/{}",
                *eaten
            );
        }
        // This arm is the known negative control on Wine Staging 12.0-rc3.
        assert_eq!(active, 0x80004005u32 as i32);
        w::IUnknown_Release(keys);
        w::IUnknown_Release(tip);
        assert_eq!(w::ITfThreadMgrEx_Deactivate(tm), 0);
        0
    };
    w::IUnknown_Release(tm);
    status
}
#[winelib::main]
fn main() -> i32 {
    assert_eq!(
        std::env::var("WINELIB_TIP_CONTROL").as_deref(),
        Ok("isolated")
    );
    unsafe {
        assert_eq!(w::CoInitializeEx(ptr::null_mut(), 2), 0);
        let status = probe();
        w::CoUninitialize();
        eprintln!("TIP teardown status={status}");
        status
    }
}
