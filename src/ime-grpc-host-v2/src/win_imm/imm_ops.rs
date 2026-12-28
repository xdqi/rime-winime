#[cfg(not(ime_companion))]
pub use crate::backend::windows::get_candidate_list;
use crate::win_model::{Candidate, Menu};
use windows::core::{s, PCWSTR};
use windows::Win32::Foundation::{BOOL, HMODULE, HWND, LPARAM, WPARAM};
use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
use windows::Win32::UI::Input::Ime::{
    ImmGenerateMessage, ImmGetCandidateListW, ImmGetCompositionStringW, ImmSetConversionStatus,
    ATTR_TARGET_CONVERTED, ATTR_TARGET_NOTCONVERTED, CANDIDATELIST, GCS_COMPATTR, GCS_COMPSTR,
    GCS_CURSORPOS, GCS_RESULTSTR, HIMC, IME_CMODE_NATIVE, TRANSMSGLIST,
};
use windows::Win32::UI::Input::KeyboardAndMouse::HKL;
use windows::Win32::UI::WindowsAndMessaging::GetWindowTextW;

#[link(name = "imm32")]
extern "system" {
    fn ImmProcessKey(hwnd: HWND, hkl: HKL, vk: u32, lparam: LPARAM, hotkey: u32) -> u32;
    fn ImmTranslateMessage(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> BOOL;
}

pub type PImeInquire = unsafe extern "system" fn(
    lp_imeinfo: *mut windows::Win32::UI::Input::Ime::IMEINFO,
    lpsz_wnd_class: *mut u16,
    dw_system_info_flags: u32,
) -> BOOL;
pub type PImeSelect = unsafe extern "system" fn(h_imc: HIMC, f_select: BOOL) -> BOOL;
pub type PImeProcessKey = unsafe extern "system" fn(
    h_imc: HIMC,
    v_key: u32,
    l_key_data: u32,
    lpb_key_state: *const u8,
) -> BOOL;
pub type PImeToAsciiEx = unsafe extern "system" fn(
    u_vkey: u32,
    u_scan_code: u32,
    lpb_key_state: *const u8,
    lp_trans_msg_list: *mut TRANSMSGLIST,
    fu_state: u32,
    h_imc: HIMC,
) -> u32;
pub type PImeNotifyIME =
    unsafe extern "system" fn(h_imc: HIMC, action: u32, index: u32, value: u32) -> BOOL;
pub type PImeSetActiveContext = unsafe extern "system" fn(h_imc: HIMC, f_activate: BOOL) -> BOOL;

pub fn imm_generate_message(himc: HIMC) -> bool {
    unsafe { ImmGenerateMessage(himc).as_bool() }
}

pub fn imm_set_native_conversion_status(himc: HIMC) -> bool {
    unsafe { ImmSetConversionStatus(himc, IME_CMODE_NATIVE, Default::default()).as_bool() }
}

pub fn imm_process_key(hwnd: HWND, hkl: HKL, vk: u32, lparam: u32) -> u32 {
    unsafe { ImmProcessKey(hwnd, hkl, vk, LPARAM(lparam as isize), u32::MAX) }
}

pub fn imm_translate_message(hwnd: HWND, message: u32, wparam: usize, lparam: u32) -> bool {
    unsafe { ImmTranslateMessage(hwnd, message, WPARAM(wparam), LPARAM(lparam as isize)).as_bool() }
}

pub fn get_window_text(hwnd: HWND) -> String {
    let mut buf = vec![0u16; 1024];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len <= 0 {
        String::new()
    } else {
        String::from_utf16_lossy(&buf[..len as usize])
    }
}

#[derive(Clone, Copy)]
pub struct ImeFunctions {
    pub h_module: HMODULE,
    pub inquire: PImeInquire,
    pub select: PImeSelect,
    pub process_key: PImeProcessKey,
    pub to_ascii_ex: PImeToAsciiEx,
    pub notify_ime: Option<PImeNotifyIME>,
    pub set_active_context: Option<PImeSetActiveContext>,
}

unsafe impl Send for ImeFunctions {}
unsafe impl Sync for ImeFunctions {}

pub fn load_ime_dll(path: PCWSTR) -> Result<ImeFunctions, windows::core::Error> {
    unsafe {
        let h_module = LoadLibraryW(path)?;

        let required = |name| {
            GetProcAddress(h_module, name).ok_or_else(|| {
                // The control EXE fails fast on an incompatible DLL, rather than
                // binding its listener without an engine. The PE reports FAILED.
                if !cfg!(ime_companion) {
                    panic!("Missing required IME export: {name:?}");
                }
                let error = windows::core::Error::from_win32();
                let _ = windows::Win32::Foundation::FreeLibrary(h_module);
                error
            })
        };
        let inquire_ptr = required(s!("ImeInquire"))?;
        let select_ptr = required(s!("ImeSelect"))?;
        let process_key_ptr = required(s!("ImeProcessKey"))?;
        let to_ascii_ex_ptr = required(s!("ImeToAsciiEx"))?;
        let notify_ime_ptr = GetProcAddress(h_module, s!("NotifyIME"));
        let set_active_context_ptr = GetProcAddress(h_module, s!("ImeSetActiveContext"));

        Ok(ImeFunctions {
            h_module,
            inquire: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(
                    *mut windows::Win32::UI::Input::Ime::IMEINFO,
                    *mut u16,
                    u32,
                ) -> windows::Win32::Foundation::BOOL,
            >(inquire_ptr),
            select: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(
                    windows::Win32::UI::Input::Ime::HIMC,
                    windows::Win32::Foundation::BOOL,
                ) -> windows::Win32::Foundation::BOOL,
            >(select_ptr),
            process_key: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(
                    windows::Win32::UI::Input::Ime::HIMC,
                    u32,
                    u32,
                    *const u8,
                ) -> windows::Win32::Foundation::BOOL,
            >(process_key_ptr),
            to_ascii_ex: std::mem::transmute::<
                unsafe extern "system" fn() -> isize,
                unsafe extern "system" fn(
                    u32,
                    u32,
                    *const u8,
                    *mut windows::Win32::UI::Input::Ime::TRANSMSGLIST,
                    u32,
                    windows::Win32::UI::Input::Ime::HIMC,
                ) -> u32,
            >(to_ascii_ex_ptr),
            notify_ime: notify_ime_ptr.map(|ptr| {
                std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(
                        windows::Win32::UI::Input::Ime::HIMC,
                        u32,
                        u32,
                        u32,
                    )
                        -> windows::Win32::Foundation::BOOL,
                >(ptr)
            }),
            set_active_context: set_active_context_ptr.map(|ptr| {
                std::mem::transmute::<
                    unsafe extern "system" fn() -> isize,
                    unsafe extern "system" fn(
                        windows::Win32::UI::Input::Ime::HIMC,
                        windows::Win32::Foundation::BOOL,
                    )
                        -> windows::Win32::Foundation::BOOL,
                >(ptr)
            }),
        })
    }
}

pub struct CompositionData {
    pub text: String,
    pub cursor_pos: i32,
    pub sel_start: i32,
    pub sel_end: i32,
}

pub fn get_composition_string(himc: HIMC) -> Option<CompositionData> {
    unsafe {
        let size = ImmGetCompositionStringW(himc, GCS_COMPSTR, None, 0);
        if size <= 0 {
            return None;
        }

        let mut buffer: Vec<u16> = vec![0; (size / 2) as usize];
        let bytes_copied = ImmGetCompositionStringW(
            himc,
            GCS_COMPSTR,
            Some(buffer.as_mut_ptr() as *mut _),
            size as u32,
        );

        if bytes_copied > 0 {
            let u16_len = (bytes_copied / 2) as usize;
            let actual_buffer = &buffer[0..u16_len];
            let text = String::from_utf16_lossy(actual_buffer);

            let utf16_to_utf8_offset = |u16_idx: usize| -> i32 {
                let limited = &actual_buffer[0..usize::min(u16_idx, actual_buffer.len())];
                String::from_utf16_lossy(limited).len() as i32
            };

            // Get cursor pos, which IMM returns in characters natively!
            let mut cursor_pos = ImmGetCompositionStringW(himc, GCS_CURSORPOS, None, 0);
            if cursor_pos < 0 {
                cursor_pos = actual_buffer.len() as i32; // fallback to the end
            }
            let u8_cursor_pos = utf16_to_utf8_offset(cursor_pos as usize);

            // GCS_COMPATTR
            let attr_size = ImmGetCompositionStringW(himc, GCS_COMPATTR, None, 0);
            let mut u16_sel_start = 0;
            let mut u16_sel_end = actual_buffer.len() as i32;

            if attr_size > 0 {
                let mut attr_buffer: Vec<u8> = vec![0; attr_size as usize];
                if ImmGetCompositionStringW(
                    himc,
                    GCS_COMPATTR,
                    Some(attr_buffer.as_mut_ptr() as *mut _),
                    attr_size as u32,
                ) > 0
                {
                    let mut start = -1;
                    let mut end = -1;
                    for (i, &attr) in attr_buffer.iter().enumerate() {
                        if attr == ATTR_TARGET_CONVERTED as u8
                            || attr == ATTR_TARGET_NOTCONVERTED as u8
                        {
                            if start == -1 {
                                start = i as i32;
                            }
                            end = (i + 1) as i32;
                        }
                    }
                    if start != -1 {
                        u16_sel_start = start;
                        u16_sel_end = end;
                    }
                }
            }

            let u8_sel_start = utf16_to_utf8_offset(u16_sel_start as usize);
            let u8_sel_end = utf16_to_utf8_offset(u16_sel_end as usize);

            Some(CompositionData {
                text,
                cursor_pos: u8_cursor_pos,
                sel_start: u8_sel_start,
                sel_end: u8_sel_end,
            })
        } else {
            None
        }
    }
}

pub fn get_result_string(himc: HIMC) -> Option<String> {
    unsafe {
        let size = ImmGetCompositionStringW(himc, GCS_RESULTSTR, None, 0);
        if size <= 0 {
            return None;
        }

        let mut buffer: Vec<u16> = vec![0; (size / 2) as usize];
        let bytes_copied = ImmGetCompositionStringW(
            himc,
            GCS_RESULTSTR,
            Some(buffer.as_mut_ptr() as *mut _),
            size as u32,
        );
        if bytes_copied > 0 {
            Some(String::from_utf16_lossy(&buffer))
        } else {
            None
        }
    }
}

pub(crate) fn candidate_menu(himc: HIMC) -> Option<Menu> {
    let size = unsafe { ImmGetCandidateListW(himc, 0, None, 0) };
    if (size as usize) < std::mem::size_of::<CANDIDATELIST>() {
        return None;
    }
    // DWORD alignment is required for the header and its variable offset array.
    let mut words = vec![0u32; (size as usize).div_ceil(4)];
    let copied = unsafe { ImmGetCandidateListW(himc, 0, Some(words.as_mut_ptr().cast()), size) };
    if copied == 0 || copied > size {
        return None;
    }
    let bytes = unsafe { std::slice::from_raw_parts(words.as_ptr().cast::<u8>(), copied as usize) };
    decode_candidates(bytes)
}

fn decode_candidates(bytes: &[u8]) -> Option<Menu> {
    const HEADER: usize = std::mem::offset_of!(CANDIDATELIST, dwOffset) / 4;
    let word = |i: usize| {
        let raw = bytes.get(i * 4..i * 4 + 4)?;
        Some(u32::from_le_bytes(raw.try_into().ok()?) as usize)
    };
    let count = word(2)?;
    let selection = word(3)?;
    let start = word(4)?;
    let size = word(5)?;
    let slots = (bytes.len() / 4).checked_sub(HEADER)?;
    if count == 0 || count > slots {
        return None;
    }
    let size = if size == 0 { count } else { size };
    // A full CANDIDATELIST has absolute indices. Some IMEs instead return
    // just the current page, with zero-padded slots before the real offsets.
    let first = if start < count { start } else { 0 };
    let end = first + size.min(count - first);
    let mut base = HEADER;
    while word(base)? == 0 {
        base += 1;
    }
    if base - HEADER > slots - count {
        return None;
    }
    let mut candidates = Vec::new();
    for index in first..end {
        let offset = word(base + index)?;
        // Never compact a broken list: that would select a different item.
        if offset < (base + count) * 4 || offset % 2 != 0 {
            return None;
        }
        let mut text = Vec::new();
        let mut chars = bytes.get(offset..)?.chunks_exact(2);
        loop {
            let pair = chars.next()?;
            let ch = u16::from_le_bytes([pair[0], pair[1]]);
            if ch == 0 {
                break;
            }
            text.push(ch);
        }
        candidates.push(Candidate {
            text: String::from_utf16_lossy(&text),
            ..Default::default()
        });
    }
    let selected = selection.checked_sub(start).unwrap_or(selection);
    Some(Menu {
        page_size: size.try_into().ok()?,
        page_no: (start / size).try_into().ok()?,
        // A full single-page snapshot alone cannot tell us if more exist.
        is_last_page: end == count && (start != 0 || count < size),
        highlighted_candidate_index: if selected < candidates.len() {
            selected as i32
        } else {
            0
        },
        num_candidates: candidates.len().try_into().ok()?,
        candidates,
        ..Default::default()
    })
}
