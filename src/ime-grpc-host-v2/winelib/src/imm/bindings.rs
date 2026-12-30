//! Build-script inputs for the shared system table and the selected IME DLL.

use winelib_bindgen::{builder, Bindgen};

pub fn system(b: &mut Bindgen) {
    b.filters([
        "GetCurrentThreadId",
        "GetLastError",
        "GetModuleHandleW",
        "RegisterClassW",
        "UnregisterClassW",
        "CreateWindowExW",
        "DestroyWindow",
        "DefWindowProcW",
        "SendMessageW",
        "PeekMessageW",
        "TranslateMessage",
        "DispatchMessageW",
        "SetKeyboardState",
        "ToUnicode",
        "ImmCreateContext",
        "ImmAssociateContext",
        "ImmAssociateContextEx",
        "ImmDestroyContext",
        "ImmGetDefaultIMEWnd",
        "ImmSetOpenStatus",
        "ImmSetConversionStatus",
        "ImmGetCompositionStringW",
        "ImmGetCandidateListW",
    ]);
}

pub fn library() -> Bindgen {
    let mut b = builder();
    b.abi(include_str!("exports.rs"))
        .dynamic_library_name("Imm")
        .optional("ImeSetActiveContext");
    b
}
