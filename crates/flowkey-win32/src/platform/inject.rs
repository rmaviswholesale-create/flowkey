use std::mem::size_of;
use std::thread;
use std::time::Duration;

use flowkey_core::privacy::AppCategory;
use flowkey_input::debouncer::VK_BACK;
use flowkey_input::injector::{InjectionMethod, InjectionPlan};
use windows::Win32::Foundation::{HANDLE, HGLOBAL};
use windows::Win32::System::DataExchange::{
    CloseClipboard, EmptyClipboard, GetClipboardData, OpenClipboard, SetClipboardData,
};
use windows::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};
use windows::Win32::System::Ole::CF_UNICODETEXT;
use windows::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP, KEYEVENTF_UNICODE,
    VIRTUAL_KEY, VK_CONTROL, VK_INSERT, VK_RETURN, VK_SHIFT,
};

fn make_vk_input(vk: u16, key_up: bool) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: 0,
                dwFlags: if key_up {
                    KEYEVENTF_KEYUP
                } else {
                    Default::default()
                },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn make_unicode_input(code_unit: u16, key_up: bool) -> INPUT {
    let flags = if key_up {
        KEYEVENTF_UNICODE | KEYEVENTF_KEYUP
    } else {
        KEYEVENTF_UNICODE
    };
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(0),
                wScan: code_unit,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    }
}

fn dispatch_inputs(inputs: &[INPUT]) -> Result<(), String> {
    if inputs.is_empty() {
        return Ok(());
    }
    const BATCH_SIZE: usize = 256;
    for chunk in inputs.chunks(BATCH_SIZE) {
        let sent = unsafe { SendInput(chunk, size_of::<INPUT>() as i32) };
        if sent != chunk.len() as u32 {
            return Err(format!(
                "SendInput sent {sent} of {} events",
                chunk.len()
            ));
        }
    }
    Ok(())
}

pub fn send_unicode_text(text: &str) -> Result<(), String> {
    if text.is_empty() {
        return Ok(());
    }
    let mut inputs = Vec::with_capacity(text.len() * 2);
    let mut chars = text.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            inputs.push(make_vk_input(VK_RETURN.0, false));
            inputs.push(make_vk_input(VK_RETURN.0, true));
            continue;
        }
        if ch == '\n' {
            inputs.push(make_vk_input(VK_RETURN.0, false));
            inputs.push(make_vk_input(VK_RETURN.0, true));
            continue;
        }
        let mut buf = [0u16; 2];
        for unit in ch.encode_utf16(&mut buf) {
            inputs.push(make_unicode_input(*unit, false));
            inputs.push(make_unicode_input(*unit, true));
        }
    }
    dispatch_inputs(&inputs)
}

pub fn send_vk(vk: u16) -> Result<(), String> {
    let inputs = [make_vk_input(vk, false), make_vk_input(vk, true)];
    dispatch_inputs(&inputs)
}

pub fn send_vk_chord(modifiers: &[u16], vk: u16) -> Result<(), String> {
    let mut inputs = Vec::with_capacity(modifiers.len() * 2 + 2);
    for &m in modifiers {
        inputs.push(make_vk_input(m, false));
    }
    inputs.push(make_vk_input(vk, false));
    inputs.push(make_vk_input(vk, true));
    for &m in modifiers.iter().rev() {
        inputs.push(make_vk_input(m, true));
    }
    dispatch_inputs(&inputs)
}

pub fn clipboard_get_text() -> Option<String> {
    unsafe {
        if OpenClipboard(None).is_err() {
            return None;
        }
        let result = (|| {
            let handle = GetClipboardData(CF_UNICODETEXT.0 as u32).ok()?;
            let hglobal = HGLOBAL(handle.0);
            let ptr = GlobalLock(hglobal) as *const u16;
            if ptr.is_null() {
                return None;
            }
            let mut len = 0usize;
            while len < 1_048_576 && *ptr.add(len) != 0 {
                len += 1;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            let text = String::from_utf16_lossy(slice);
            let _ = GlobalUnlock(hglobal);
            Some(text)
        })();
        let _ = CloseClipboard();
        result
    }
}

pub fn clipboard_set_text(text: &str) -> Result<(), String> {
    let utf16: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    let byte_len = utf16.len() * size_of::<u16>();

    unsafe {
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len)
            .map_err(|e| format!("GlobalAlloc failed: {e}"))?;
        let ptr = GlobalLock(hmem) as *mut u16;
        if ptr.is_null() {
            return Err("GlobalLock returned null".to_string());
        }
        std::ptr::copy_nonoverlapping(utf16.as_ptr(), ptr, utf16.len());
        let _ = GlobalUnlock(hmem);

        let mut opened = false;
        for _ in 0..5 {
            if OpenClipboard(None).is_ok() {
                opened = true;
                break;
            }
            thread::sleep(Duration::from_millis(5));
        }
        if !opened {
            return Err("OpenClipboard failed".to_string());
        }

        let res = (|| {
            EmptyClipboard().map_err(|e| format!("EmptyClipboard failed: {e}"))?;
            SetClipboardData(CF_UNICODETEXT.0 as u32, Some(HANDLE(hmem.0)))
                .map_err(|e| format!("SetClipboardData failed: {e}"))?;
            Ok(())
        })();
        let _ = CloseClipboard();
        res
    }
}

fn paste_via_clipboard(
    text: &str,
    modifiers: &[u16],
    key: u16,
    restore_clipboard: bool,
) -> Result<(), String> {
    let saved = if restore_clipboard {
        clipboard_get_text()
    } else {
        None
    };
    clipboard_set_text(text)?;
    thread::sleep(Duration::from_millis(20));
    let paste_res = send_vk_chord(modifiers, key);
    thread::sleep(Duration::from_millis(55));
    if let Some(prev) = saved {
        let _ = clipboard_set_text(&prev);
    }
    paste_res
}

pub fn execute_injection_plan(plan: &InjectionPlan) -> Result<(), String> {
    if plan.final_text.is_empty() {
        return Ok(());
    }
    match &plan.method {
        InjectionMethod::DirectUnicode => send_unicode_text(&plan.final_text),
        InjectionMethod::ClipboardCtrlV => paste_via_clipboard(
            &plan.final_text,
            &[VK_CONTROL.0],
            b'V' as u16,
            plan.restore_clipboard,
        ),
        InjectionMethod::ClipboardCtrlShiftV => paste_via_clipboard(
            &plan.final_text,
            &[VK_CONTROL.0, VK_SHIFT.0],
            b'V' as u16,
            plan.restore_clipboard,
        ),
        InjectionMethod::ClipboardShiftInsert => paste_via_clipboard(
            &plan.final_text,
            &[VK_SHIFT.0],
            VK_INSERT.0,
            plan.restore_clipboard,
        ),
        InjectionMethod::ClipboardOnlyFallback { reason } => {
            tracing::info!("Clipboard fallback injection: {reason}");
            clipboard_set_text(&plan.final_text)
        }
    }
}

pub fn read_selection_via_clipboard() -> Option<String> {
    let saved = clipboard_get_text();
    let sentinel = "__FLOWKEY_EMPTY_SEL__";
    let _ = clipboard_set_text(sentinel);
    let _ = send_vk_chord(&[VK_CONTROL.0], b'C' as u16);
    thread::sleep(Duration::from_millis(50));
    let copied = clipboard_get_text();
    if let Some(prev) = saved {
        let _ = clipboard_set_text(&prev);
    }
    copied.filter(|s| s != sentinel && !s.is_empty())
}

pub fn undo_last(category: AppCategory, utf16_len: usize) -> Result<(), String> {
    if category == AppCategory::Terminal {
        let count = utf16_len.min(512);
        let mut inputs = Vec::with_capacity(count * 2);
        for _ in 0..count {
            inputs.push(make_vk_input(VK_BACK, false));
            inputs.push(make_vk_input(VK_BACK, true));
        }
        dispatch_inputs(&inputs)
    } else {
        send_vk_chord(&[VK_CONTROL.0], b'Z' as u16)
    }
}
