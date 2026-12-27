use std::sync::atomic::{AtomicIsize, AtomicU8, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Instant;

use flowkey_input::debouncer::{HookDecision, KeyEventKind, StuckKeyDebouncer};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::System::Threading::GetCurrentThreadId;
use windows::Win32::UI::WindowsAndMessaging::{
    CallNextHookEx, DispatchMessageW, GetMessageW, PostMessageW, PostThreadMessageW,
    SetWindowsHookExW, TranslateMessage, UnhookWindowsHookEx, HHOOK, KBDLLHOOKSTRUCT,
    LLKHF_INJECTED, MSG, MSLLHOOKSTRUCT, WH_KEYBOARD_LL, WH_MOUSE_LL, WM_APP, WM_KEYDOWN,
    WM_KEYUP, WM_QUIT, WM_SYSKEYDOWN, WM_SYSKEYUP, WM_XBUTTONDOWN, WM_XBUTTONUP,
};

pub const WM_FLOWKEY_HOTKEY_DOWN: u32 = WM_APP + 101;
pub const WM_FLOWKEY_HOTKEY_UP: u32 = WM_APP + 102;

const LLMHF_INJECTED: u32 = 0x0000_0001;

struct HookSharedState {
    debouncer: Mutex<Arc<Mutex<StuckKeyDebouncer>>>,
    pill_hwnd: AtomicIsize,
    hotkey_xbutton: AtomicU8,
    epoch: Instant,
}

static HOOK_STATE: OnceLock<HookSharedState> = OnceLock::new();

fn hook_state() -> Option<&'static HookSharedState> {
    HOOK_STATE.get()
}

pub struct HookController {
    thread_id: u32,
    join_handle: Option<JoinHandle<()>>,
}

impl HookController {
    pub fn start(
        debouncer: Arc<Mutex<StuckKeyDebouncer>>,
        pill_hwnd: HWND,
        hotkey_xbutton: Option<u8>,
    ) -> Result<Self, String> {
        let state = HOOK_STATE.get_or_init(|| HookSharedState {
            debouncer: Mutex::new(Arc::clone(&debouncer)),
            pill_hwnd: AtomicIsize::new(pill_hwnd.0 as isize),
            hotkey_xbutton: AtomicU8::new(hotkey_xbutton.unwrap_or(0)),
            epoch: Instant::now(),
        });

        if let Ok(mut guard) = state.debouncer.lock() {
            *guard = debouncer;
        }
        state.pill_hwnd.store(pill_hwnd.0 as isize, Ordering::SeqCst);
        state
            .hotkey_xbutton
            .store(hotkey_xbutton.unwrap_or(0), Ordering::SeqCst);

        let (tx, rx) = std::sync::mpsc::sync_channel::<Result<u32, String>>(1);

        let handle = thread::Builder::new()
            .name("flowkey-ll-hooks".to_string())
            .spawn(move || unsafe {
                let tid = GetCurrentThreadId();
                let hmod = GetModuleHandleW(PCWSTR::null()).ok().map(|h| h.into());

                let kb_hook: HHOOK =
                    match SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard_hook_proc), hmod, 0) {
                        Ok(h) => h,
                        Err(e) => {
                            let _ = tx.send(Err(format!("SetWindowsHookExW(WH_KEYBOARD_LL): {e}")));
                            return;
                        }
                    };

                let mouse_hook: Option<HHOOK> =
                    SetWindowsHookExW(WH_MOUSE_LL, Some(mouse_hook_proc), hmod, 0).ok();

                let _ = tx.send(Ok(tid));

                let mut msg = MSG::default();
                while GetMessageW(&mut msg, None, 0, 0).as_bool() {
                    let _ = TranslateMessage(&msg);
                    DispatchMessageW(&msg);
                }

                let _ = UnhookWindowsHookEx(kb_hook);
                if let Some(mh) = mouse_hook {
                    let _ = UnhookWindowsHookEx(mh);
                }
            })
            .map_err(|e| format!("spawn hook thread failed: {e}"))?;

        let thread_id = rx
            .recv()
            .map_err(|_| "hook thread exited before reporting status".to_string())??;

        Ok(Self {
            thread_id,
            join_handle: Some(handle),
        })
    }

    pub fn set_hotkey_xbutton(&self, xbutton: Option<u8>) {
        if let Some(state) = hook_state() {
            state
                .hotkey_xbutton
                .store(xbutton.unwrap_or(0), Ordering::SeqCst);
        }
    }

    pub fn set_pill_hwnd(&self, pill_hwnd: HWND) {
        if let Some(state) = hook_state() {
            state
                .pill_hwnd
                .store(pill_hwnd.0 as isize, Ordering::SeqCst);
        }
    }

    pub fn stop(&mut self) {
        if self.thread_id != 0 {
            unsafe {
                let _ = PostThreadMessageW(self.thread_id, WM_QUIT, WPARAM(0), LPARAM(0));
            }
            self.thread_id = 0;
        }
        if let Some(handle) = self.join_handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for HookController {
    fn drop(&mut self) {
        self.stop();
    }
}

unsafe extern "system" fn keyboard_hook_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if ncode < 0 {
        return CallNextHookEx(None, ncode, wparam, lparam);
    }

    let kbd = &*(lparam.0 as *const KBDLLHOOKSTRUCT);

    // CRITICAL: Never intercept synthetic / injected events from FlowKey itself.
    if (kbd.flags.0 & LLKHF_INJECTED.0) != 0 {
        return CallNextHookEx(None, ncode, wparam, lparam);
    }

    let msg = wparam.0 as u32;
    let kind = match msg {
        WM_KEYDOWN | WM_SYSKEYDOWN => KeyEventKind::KeyDown,
        WM_KEYUP | WM_SYSKEYUP => KeyEventKind::KeyUp,
        _ => return CallNextHookEx(None, ncode, wparam, lparam),
    };

    if let Some(state) = hook_state() {
        let now_ms = state.epoch.elapsed().as_millis() as u64;
        if let Ok(deb_arc) = state.debouncer.lock() {
            if let Ok(mut debouncer) = deb_arc.lock() {
                let decision = debouncer.on_key_event(kbd.vkCode as u16, kind, false, now_ms);
                // NEVER swallow WM_KEYUP / WM_SYSKEYUP!
                if kind == KeyEventKind::KeyDown && decision != HookDecision::Allow {
                    return LRESULT(1);
                }
            }
        }
    }

    CallNextHookEx(None, ncode, wparam, lparam)
}

unsafe extern "system" fn mouse_hook_proc(
    ncode: i32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if ncode < 0 {
        return CallNextHookEx(None, ncode, wparam, lparam);
    }

    let ms = &*(lparam.0 as *const MSLLHOOKSTRUCT);
    if (ms.flags & LLMHF_INJECTED) != 0 {
        return CallNextHookEx(None, ncode, wparam, lparam);
    }

    let msg = wparam.0 as u32;
    if msg != WM_XBUTTONDOWN && msg != WM_XBUTTONUP {
        return CallNextHookEx(None, ncode, wparam, lparam);
    }

    if let Some(state) = hook_state() {
        let configured = state.hotkey_xbutton.load(Ordering::Relaxed);
        if configured != 0 {
            let xbtn = ((ms.mouseData >> 16) & 0xFFFF) as u16;
            if xbtn == configured as u16 {
                let raw_hwnd = state.pill_hwnd.load(Ordering::Relaxed);
                if raw_hwnd != 0 {
                    let hwnd = HWND(raw_hwnd as *mut core::ffi::c_void);
                    let custom_msg = if msg == WM_XBUTTONDOWN {
                        WM_FLOWKEY_HOTKEY_DOWN
                    } else {
                        WM_FLOWKEY_HOTKEY_UP
                    };
                    let _ = PostMessageW(Some(hwnd), custom_msg, WPARAM(xbtn as usize), LPARAM(0));
                    return LRESULT(1);
                }
            }
        }
    }

    CallNextHookEx(None, ncode, wparam, lparam)
}
