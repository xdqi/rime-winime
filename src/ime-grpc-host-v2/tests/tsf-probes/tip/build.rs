use winelib_bindgen::ComReturn::*;
fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let mut b = winelib_bindgen::builder();
    b.filters([
        "CoInitializeEx",
        "CoUninitialize",
        "CoCreateInstance",
        "GetCurrentThreadId",
        "SysAllocStringLen",
        "SysStringLen",
        "SysFreeString",
        "MapVirtualKeyW",
        "PeekMessageW",
        "TranslateMessage",
        "DispatchMessageW",
    ])
    .com_interface(
        "unknwn.h",
        "IUnknown",
        &["QueryInterface", "AddRef", "Release"],
        false,
    )
    .com_interface(
        "msctf.h",
        "ITfThreadMgrEx",
        &[
            "ActivateEx",
            "Deactivate",
            "SetFocus",
            "GetFocus",
            "CreateDocumentMgr",
            "GetGlobalCompartment",
            "IsThreadFocus",
            "GetActiveFlags",
        ],
        true,
    )
    .com_interface(
        "msctf.h",
        "ITfDocumentMgr",
        &["CreateContext", "Push", "Pop"],
        true,
    )
    .com_interface(
        "msctf.h",
        "ITfTextInputProcessor",
        &["Activate", "Deactivate"],
        false,
    )
    .com_interface(
        "msctf.h",
        "ITfKeystrokeMgr",
        &[
            "AdviseKeyEventSink",
            "UnadviseKeyEventSink",
            "GetForeground",
            "TestKeyDown",
            "TestKeyUp",
            "KeyDown",
            "KeyUp",
        ],
        true,
    )
    .com_interface("tipex.h", "ITfTextInputProcessorEx", &["ActivateEx"], false)
    .com_interface("msctf.h", "ITfSourceSingle", &[], true)
    .com_interface(
        "msctf.h",
        "ITfSource",
        &["AdviseSink", "UnadviseSink"],
        true,
    )
    .com_interface(
        "msctf.h",
        "ITfCompartmentMgr",
        &["GetCompartment", "ClearCompartment", "EnumCompartments"],
        true,
    )
    .com_interface(
        "msctf.h",
        "ITfKeyEventSink",
        &[
            "OnSetFocus",
            "OnTestKeyDown",
            "OnKeyDown",
            "OnTestKeyUp",
            "OnKeyUp",
        ],
        false,
    )
    .com_interface(
        "tipex.h",
        "ITfCandidateListUIElement",
        &[
            "GetDocumentMgr",
            "GetCount",
            "GetSelection",
            "GetString",
            "GetCurrentPage",
            "GetPageIndex",
        ],
        false,
    )
    .com_interface("tipex.h", "ITfTextLayoutSink", &["OnLayoutChange"], false)
    .com_interface("msctf.h", "ITfContext", &[], true)
    .com_interface("msctf.h", "ITfContextComposition", &[], true)
    .com_interface("msctf.h", "ITfInsertAtSelection", &[], true)
    .com_interface("msctf.h", "ITfRange", &[], true)
    .com_interface("msctf.h", "ITfComposition", &[], true)
    .com_interface("msctf.h", "ITfContextView", &[], true)
    .com_interface("msctf.h", "ITfUIElement", &["GetDescription"], true)
    .com_interface(
        "msctf.h",
        "ITfUIElementMgr",
        &[
            "BeginUIElement",
            "GetUIElement",
            "EndUIElement",
            "EnumUIElements",
        ],
        true,
    )
    .com_interface("msctf.h", "ITfEditSession", &["DoEditSession"], false)
    .com_interface(
        "msctf.h",
        "ITfUIElementSink",
        &["BeginUIElement", "UpdateUIElement", "EndUIElement"],
        true,
    )
    .com_interface(
        "msctf.h",
        "IEnumTfUIElements",
        &["Clone", "Next", "Reset", "Skip"],
        true,
    )
    .com_implement(&[
        "ITfUIElementSink",
        "IEnumTfUIElements",
        "ITfThreadMgrEx",
        "ITfKeystrokeMgr",
        "ITfSourceSingle",
        "ITfUIElementMgr",
        "ITfUIElement",
        "ITfSource",
        "ITfCompartmentMgr",
    ])
    .com_typed(
        "ITfCandidateListUIElement",
        &[("GetString", Bstr), ("GetDocumentMgr", Interface)],
    )
    .com_typed(
        "IEnumTfUIElements",
        &[("Clone", Interface), ("Reset", Status), ("Skip", Status)],
    )
    .com_typed(
        "ITfUIElementSink",
        &[("UpdateUIElement", Status), ("EndUIElement", Status)],
    )
    .com_typed("ITfUIElement", &[("GetDescription", Bstr)])
    .com_typed(
        "ITfUIElementMgr",
        &[
            ("BeginUIElement", InOutBoolU32),
            ("UpdateUIElement", Status),
            ("EndUIElement", Status),
            ("GetUIElement", Interface),
            ("EnumUIElements", Interface),
        ],
    )
    .com_typed(
        "ITfThreadMgrEx",
        &[
            ("GetActiveFlags", U32),
            ("Deactivate", Status),
            ("SetFocus", Status),
            ("GetFocus", Interface),
            ("CreateDocumentMgr", Interface),
        ],
    )
    .com_typed(
        "ITfKeystrokeMgr",
        &[
            ("TestKeyDown", Bool),
            ("TestKeyUp", Bool),
            ("KeyDown", Bool),
            ("KeyUp", Bool),
            ("AdviseKeyEventSink", Status),
            ("UnadviseKeyEventSink", Status),
        ],
    )
    .com_typed(
        "ITfKeyEventSink",
        &[
            ("OnSetFocus", Status),
            ("OnTestKeyDown", Bool),
            ("OnKeyDown", Bool),
            ("OnTestKeyUp", Bool),
            ("OnKeyUp", Bool),
        ],
    )
    .com_projection(&[
        ("ITfCandidateListUIElement", "GetCount"),
        ("ITfCandidateListUIElement", "GetSelection"),
        ("ITfCandidateListUIElement", "GetCurrentPage"),
    ]);
    if winelib_bindgen::configure().0 != "wow64" {
        b.write();
        return;
    }
    winelib_bindgen::wow64_app().bindings("w", &b).write();
    println!("cargo:rerun-if-changed=tipex.h");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("winelib/tipex.h"), include_bytes!("tipex.h")).unwrap();
}
