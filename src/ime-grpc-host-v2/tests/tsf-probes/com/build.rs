fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    winelib_bindgen::wow64_app()
        .bindings(
            "w",
            winelib_bindgen::builder()
                .filters([
                    "CoInitializeEx",
                    "CoUninitialize",
                    "CoCreateInstance",
                    "GetCurrentThreadId",
                ])
                .com_interface(
                    "unknwn.h",
                    "IUnknown",
                    &["QueryInterface", "AddRef", "Release"],
                    false,
                )
                .com_interface(
                    "msctf.h",
                    "ITfThreadMgr",
                    &[
                        "Activate",
                        "Deactivate",
                        "CreateDocumentMgr",
                        "SetFocus",
                        "GetFocus",
                    ],
                    false,
                )
                .com_interface(
                    "msctf.h",
                    "ITfSource",
                    &["AdviseSink", "UnadviseSink"],
                    false,
                )
                .com_interface(
                    "msctf.h",
                    "ITfThreadMgrEx",
                    &["ActivateEx", "GetActiveFlags", "Deactivate", "Release"],
                    false,
                )
                .com_interface(
                    "msctf.h",
                    "ITfDocumentMgr",
                    &["CreateContext", "Push", "Pop"],
                    false,
                )
                .com_interface(
                    "msctf.h",
                    "ITfContext",
                    &["GetStatus", "RequestEditSession", "GetSelection"],
                    false,
                )
                .com_interface("textstor.h", "ITextStoreACPSink", &["OnLockGranted"], false)
                .com_interface(
                    "textstor.h",
                    "ITextStoreACP",
                    &["GetText", "GetSelection"],
                    true,
                )
                .com_interface("msctf.h", "ITfEditSession", &[], true)
                .com_interface("msctf.h", "ITfThreadMgrEventSink", &[], true)
                .com_interface(
                    "msctf.h",
                    "ITfUIElementSink",
                    &["BeginUIElement", "UpdateUIElement", "EndUIElement"],
                    true,
                ),
        )
        .write();
}
