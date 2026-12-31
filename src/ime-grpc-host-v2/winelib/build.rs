#[path = "src/imm/bindings.rs"]
mod imm;
use winelib_bindgen::ComReturn::*;
fn main() {
    println!("cargo:rerun-if-env-changed=IME_TSF_CONTROLS");
    println!("cargo:rustc-check-cfg=cfg(tsf_controls)");
    let controls = std::env::var("IME_TSF_CONTROLS").as_deref() == Ok("1");
    if controls {
        println!("cargo:rustc-cfg=tsf_controls");
    }
    // Test-only forward slots exercise the published vtables through the
    // actual target ABI. The release package does not export a test command.
    let check = |args: &'static [&'static str]| if controls { args } else { &[] };
    println!("cargo:rerun-if-changed=build.rs");
    let proto = "../../grpc-contract-v2/proto";
    tonic_build::configure()
        .build_client(false)
        .compile_protos(&[format!("{proto}/rime_service.proto")], &[proto])
        .expect("compile the v2 RPC contract");
    println!("cargo:rerun-if-changed=src/imm");
    let native = winelib_bindgen::configure().0 != "wow64";
    let mut b = winelib_bindgen::builder();
    imm::system(&mut b);
    let mut tip = winelib_bindgen::builder();
    println!("cargo:rerun-if-changed=src/tsf/exports.rs");
    tip.abi(include_str!("src/tsf/exports.rs"))
        .dynamic_library_name("Factory");
    b.filters([
        "GetCommandLineW",
        "CommandLineToArgvW",
        "LocalFree",
        "lstrlenW",
        "VkKeyScanW",
        "SetKeyboardState",
        "VariantCopy",
        "VariantClear",
        "SetFocus",
        "GetFocus",
        "GetForegroundWindow",
        "SetForegroundWindow",
        "ShowWindow",
        "SetWindowPos",
        "GetWindowTextLengthW",
        "GetWindowTextW",
        "SetWindowTextW",
        "RegOpenKeyExW",
        "RegEnumKeyExW",
        "RegQueryValueExW",
        "RegCloseKey",
        "ExpandEnvironmentStringsW",
    ]);
    b.filters([
        "CoInitializeEx",
        "CoUninitialize",
        "CoCreateInstance",
        "GetCurrentThreadId",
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
    .com_interface("unknwn.h", "IClassFactory", &["CreateInstance"], false)
    .com_interface(
        "msctf.h",
        "ITfThreadMgrEx",
        &[
            "Activate",
            "AssociateFocus",
            "EnumDocumentMgrs",
            "GetFunctionProvider",
            "EnumFunctionProviders",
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
            "PreserveKey",
            "UnpreserveKey",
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
        controls,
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
    .com_interface(
        "msctf.h",
        "ITfContext",
        check(&[
            "RequestEditSession",
            "GetStart",
            "GetProperty",
            "GetSelection",
        ]),
        true,
    )
    .com_interface(
        "msctf.h",
        "ITfContextComposition",
        check(&["StartComposition", "FindComposition"]),
        true,
    )
    .com_interface(
        "msctf.h",
        "ITfInsertAtSelection",
        check(&["InsertTextAtSelection"]),
        true,
    )
    .com_interface("msctf.h", "ITfRange", &[], true)
    .com_interface(
        "msctf.h",
        "ITfComposition",
        check(&["EndComposition"]),
        true,
    )
    .com_interface(
        "msctf.h",
        "ITfCompositionSink",
        &["OnCompositionTerminated"],
        false,
    )
    .com_interface("msctf.h", "ITfContextView", &[], true)
    .com_interface("msctf.h", "ITfUIElement", &[], false)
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
    .com_interface("msctf.h", "ITfEditSession", &["DoEditSession"], controls)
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
    .com_interface(
        "textstor.h",
        "ITextStoreACP",
        check(&["AdviseSink", "UnadviseSink", "RequestLock", "GetEndACP"]),
        true,
    )
    .com_interface(
        "textstor.h",
        "ITextStoreACPSink",
        &[
            "OnLockGranted",
            "OnTextChange",
            "OnSelectionChange",
            "OnLayoutChange",
        ],
        controls,
    )
    .com_interface(
        "msctf.h",
        "ITfContextOwnerCompositionSink",
        check(&["OnStartComposition", "OnEndComposition"]),
        true,
    )
    .com_interface("msctf.h", "ITfCompositionView", &["GetRange"], true)
    .com_interface("msctf.h", "IEnumITfCompositionView", check(&["Next"]), true)
    .com_interface("msctf.h", "ITfRangeACP", &["GetExtent"], true)
    .com_interface("msctf.h", "ITfPropertyStore", &["GetData"], false)
    .com_interface("msctf.h", "IEnumTfRanges", &[], true)
    .com_interface(
        "msctf.h",
        "ITfProperty",
        check(&["GetValue", "SetValue"]),
        true,
    )
    .com_interface("msctf.h", "ITfReadOnlyProperty", &[], true)
    .com_interface(
        "msctf.h",
        "ITfCompartment",
        &["GetValue", "SetValue"],
        false,
    )
    .com_interface(
        "msctf.h",
        "ITfInputProcessorProfiles",
        &[
            "ChangeCurrentLanguage",
            "GetCurrentLanguage",
            "GetActiveLanguageProfile",
            "EnumLanguageProfiles",
            "ActivateLanguageProfile",
        ],
        false,
    )
    .com_interface("msctf.h", "IEnumTfLanguageProfiles", &["Next"], false)
    .com_interface("msctf.h", "ITfFunctionProvider", &["GetType"], false)
    .com_interface(
        "msctf.h",
        "ITfCategoryMgr",
        &["RegisterGUID", "GetGUID"],
        false,
    )
    .com_interface(
        "msctf.h",
        "ITfThreadMgrEventSink",
        &[
            "OnInitDocumentMgr",
            "OnUninitDocumentMgr",
            "OnSetFocus",
            "OnPushContext",
            "OnPopContext",
        ],
        controls,
    )
    .com_interface(
        "msctf.h",
        "ITfInputProcessorProfileActivationSink",
        &["OnActivated"],
        false,
    )
    .com_interface(
        "msctf.h",
        "ITfActiveLanguageProfileNotifySink",
        &["OnActivated"],
        false,
    )
    .com_interface(
        "msctf.h",
        "ITfThreadFocusSink",
        &["OnSetThreadFocus", "OnKillThreadFocus"],
        false,
    )
    .com_interface("msctf.h", "ITfTextEditSink", &["OnEndEdit"], controls)
    .com_interface(
        "msctf.h",
        "ITfEditRecord",
        check(&["GetSelectionStatus"]),
        true,
    )
    .com_interface("ctfutb.h", "ITfLangBarItemSink", &[], false)
    .com_interface(
        "ctfutb.h",
        "ITfLangBarItemMgr",
        check(&[
            "GetItemNum",
            "EnumItems",
            "AddItem",
            "GetItem",
            "RemoveItem",
        ]),
        true,
    )
    .com_interface(
        "ctfutb.h",
        "ITfLangBarItem",
        if controls && native {
            &["GetInfo", "GetStatus", "GetTooltipString", "Show"]
        } else {
            &["GetInfo", "GetStatus"]
        },
        controls || native,
    )
    .com_interface("ctfutb.h", "IEnumTfLangBarItems", check(&["Next"]), true)
    .com_interface("msctf.h", "ITfClientId", &["GetClientId"], true)
    .com_interface(
        "msctf.h",
        "ITfMessagePump",
        &["PeekMessageA", "PeekMessageW", "GetMessageA", "GetMessageW"],
        true,
    )
    .com_interface(
        "tipex.h",
        "ITfCandidateListUIElementBehavior",
        &["SetSelection", "Finalize", "Abort"],
        controls,
    )
    .com_implement(&[
        "ITfLangBarItemMgr",
        "IEnumTfLangBarItems",
        "ITfClientId",
        "ITfMessagePump",
        "ITfEditRecord",
        "ITfUIElementSink",
        "IEnumTfUIElements",
        "ITfThreadMgrEx",
        "ITfKeystrokeMgr",
        "ITfSourceSingle",
        "ITfUIElementMgr",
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
    if controls || native {
        b.filters(["SysAllocStringLen"])
            .com_implement(&["ITfLangBarItem"]);
    }
    if controls {
        b.com_implement(&[
            "ITextStoreACPSink",
            "ITfEditSession",
            "ITfTextEditSink",
            "ITfThreadMgrEventSink",
            "ITfKeyEventSink",
            "ITfCandidateListUIElementBehavior",
        ]);
    }
    if native {
        b.com_interface(
            "ctfutb.h",
            "ITfSystemLangBarItem",
            check(&["SetTooltipString"]),
            true,
        )
        .com_interface("ctfutb.h", "ITfSystemLangBarItemSink", &[], false)
        .com_implement(&["ITfSystemLangBarItem"]);
        // Only native x64 has the qualified Wine TIP factory adapter.
        b.filters([
            "GetCurrentProcess",
            "GetModuleHandleExW",
            "FreeLibrary",
            "GetProcAddress",
            "K32GetModuleInformation",
            "ImageDirectoryEntryToData",
            "VirtualProtect",
        ]);
        b.write();
        let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
        imm::library().output(out.join("ime.rs")).write();
        tip.output(out.join("tip.rs")).write();
        return;
    }
    winelib_bindgen::wow64_app()
        .bindings("w", &b)
        .bindings("ime", &imm::library())
        .bindings("tip", &tip)
        .write();
    println!("cargo:rerun-if-changed=tipex.h");
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("winelib/tipex.h"), include_bytes!("tipex.h")).unwrap();
}
