use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Sender;

use flowkey_core::config::PrivacyMode;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    Shell_NotifyIconW, NIF_ICON, NIF_MESSAGE, NIF_TIP, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NOTIFYICONDATAW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreateIcon, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyIcon,
    DestroyMenu, DestroyWindow, GetCursorPos, GetWindowLongPtrW, LoadIconW, PostMessageW,
    RegisterClassExW, SetForegroundWindow, SetWindowLongPtrW, TrackPopupMenu, CREATESTRUCTW,
    GWLP_USERDATA, HICON, IDI_APPLICATION, MF_CHECKED, MF_SEPARATOR, MF_STRING, MF_UNCHECKED,
    TPM_BOTTOMALIGN, TPM_LEFTALIGN, TPM_NONOTIFY, TPM_RETURNCMD, TPM_RIGHTBUTTON, WM_APP,
    WM_CREATE, WM_DESTROY, WM_LBUTTONDBLCLK, WM_NULL, WM_RBUTTONUP, WNDCLASSEXW,
    WS_OVERLAPPEDWINDOW,
};

use crate::platform::to_wide_null;

use super::{send_ui_event, UiEvent};

const WM_TRAY_CALLBACK: u32 = WM_APP + 200;
const TRAY_ICON_ID: u32 = 1;

const CMD_TOGGLE_DICTATION: usize = 1001;
const CMD_PRIVACY_LOCAL: usize = 1002;
const CMD_PRIVACY_HYBRID: usize = 1003;
const CMD_PRIVACY_CLOUD: usize = 1004;
const CMD_TOGGLE_KEYBOARD: usize = 1005;
const CMD_TOGGLE_DEBOUNCER: usize = 1006;
const CMD_UNDO_LAST: usize = 1007;
const CMD_OPEN_SETTINGS: usize = 1008;
const CMD_OPEN_CONFIG_DIR: usize = 1009;
const CMD_EXIT: usize = 1010;

#[derive(Debug, Clone)]
pub struct TrayStatus {
    pub is_recording: bool,
    pub privacy_mode: PrivacyMode,
    pub active_model: String,
    pub keyboard_visible: bool,
    pub debouncer_enabled: bool,
    pub blocked_keys_total: u64,
}

struct TrayInner {
    hwnd: HWND,
    wake_hwnd: HWND,
    tx: Sender<UiEvent>,
    hicon: HICON,
    status: TrayStatus,
}

pub struct TrayIcon {
    hwnd: HWND,
    inner: Rc<RefCell<TrayInner>>,
}

impl TrayIcon {
    pub fn create(
        tx: Sender<UiEvent>,
        wake_hwnd: HWND,
        initial_status: TrayStatus,
    ) -> Result<Self, String> {
        let hicon = create_tray_icon();
        let inner = Rc::new(RefCell::new(TrayInner {
            hwnd: HWND::default(),
            wake_hwnd,
            tx,
            hicon,
            status: initial_status,
        }));

        let class_name = to_wide_null("FlowKeyTrayHelper");
        let title = to_wide_null("FlowKeyTray");

        unsafe {
            let hinst = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| format!("GetModuleHandleW: {e}"))?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(tray_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let raw_ptr = Rc::into_raw(Rc::clone(&inner)) as *const core::ffi::c_void;
            let hwnd = CreateWindowExW(
                Default::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_OVERLAPPEDWINDOW,
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinst.into()),
                Some(raw_ptr),
            )
            .map_err(|e| format!("CreateWindowExW(Tray): {e}"))?;

            let nid = build_notify_icon_data(hwnd, hicon, &inner.borrow().status);
            let _ = Shell_NotifyIconW(NIM_ADD, &nid);

            Ok(Self { hwnd, inner })
        }
    }

    pub fn update_status(&self, status: TrayStatus) {
        let mut inner = self.inner.borrow_mut();
        inner.status = status;
        let nid = build_notify_icon_data(self.hwnd, inner.hicon, &inner.status);
        drop(inner);
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &nid);
        }
    }

    pub fn show_popup_menu(&self, screen_x: i32, screen_y: i32) {
        let inner = self.inner.borrow();
        show_context_menu(
            self.hwnd,
            inner.wake_hwnd,
            &inner.tx,
            &inner.status,
            screen_x,
            screen_y,
        );
    }
}

impl Drop for TrayIcon {
    fn drop(&mut self) {
        unsafe {
            let nid = NOTIFYICONDATAW {
                cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
                hWnd: self.hwnd,
                uID: TRAY_ICON_ID,
                ..Default::default()
            };
            let _ = Shell_NotifyIconW(NIM_DELETE, &nid);
            let hicon = self.inner.borrow().hicon;
            if !hicon.0.is_null() {
                let _ = DestroyIcon(hicon);
            }
            if !self.hwnd.0.is_null() {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn format_tooltip(status: &TrayStatus) -> String {
    let mode = match status.privacy_mode {
        PrivacyMode::LocalOnly => "Local Only",
        PrivacyMode::HybridAuto => "Hybrid Auto",
        PrivacyMode::CloudFast => "Cloud Fast",
    };
    format!(
        "FlowKey | {} | {} | Rescued: {}",
        mode, status.active_model, status.blocked_keys_total
    )
}

fn build_notify_icon_data(hwnd: HWND, hicon: HICON, status: &TrayStatus) -> NOTIFYICONDATAW {
    let mut nid = NOTIFYICONDATAW {
        cbSize: std::mem::size_of::<NOTIFYICONDATAW>() as u32,
        hWnd: hwnd,
        uID: TRAY_ICON_ID,
        uFlags: NIF_ICON | NIF_MESSAGE | NIF_TIP,
        uCallbackMessage: WM_TRAY_CALLBACK,
        hIcon: hicon,
        ..Default::default()
    };

    let tip = format_tooltip(status);
    let utf16: Vec<u16> = tip.encode_utf16().take(127).collect();
    for (i, &ch) in utf16.iter().enumerate() {
        nid.szTip[i] = ch;
    }
    nid
}

fn create_tray_icon() -> HICON {
    // 16x16 BGRA crisp teal capsule with white center mic dot
    let mut xor_bits = vec![0u8; 16 * 16 * 4];
    let and_bits = [0u8; (16 * 16) / 8];
    for y in 0..16 {
        for x in 0..16 {
            let dx = x as f32 - 7.5;
            let dy = y as f32 - 7.5;
            let dist = (dx * dx + dy * dy).sqrt();
            let idx = (y * 16 + x) * 4;
            if dist <= 7.2 {
                // Inside circle: inner white mic pill vs teal background
                if dx.abs() <= 1.8 && dy.abs() <= 3.5 {
                    xor_bits[idx] = 0xF9; // B
                    xor_bits[idx + 1] = 0xF5; // G
                    xor_bits[idx + 2] = 0xF1; // R
                    xor_bits[idx + 3] = 0xFF; // A
                } else {
                    // HYBRID_TEAL #14B8A6 in BGRA
                    xor_bits[idx] = 0xA6; // B
                    xor_bits[idx + 1] = 0xB8; // G
                    xor_bits[idx + 2] = 0x14; // R
                    xor_bits[idx + 3] = 0xFF; // A
                }
            }
        }
    }

    unsafe {
        if let Ok(icon) = CreateIcon(
            None,
            16,
            16,
            1,
            32,
            and_bits.as_ptr(),
            xor_bits.as_ptr(),
        ) {
            return icon;
        }
        LoadIconW(None, IDI_APPLICATION).unwrap_or_default()
    }
}

fn append_menu_item(
    hmenu: windows::Win32::UI::WindowsAndMessaging::HMENU,
    id: usize,
    label: &str,
    checked: bool,
) {
    let wide = to_wide_null(label);
    let flags = MF_STRING | if checked { MF_CHECKED } else { MF_UNCHECKED };
    unsafe {
        let _ = AppendMenuW(hmenu, flags, id, PCWSTR(wide.as_ptr()));
    }
}

fn show_context_menu(
    tray_hwnd: HWND,
    wake_hwnd: HWND,
    tx: &Sender<UiEvent>,
    status: &TrayStatus,
    screen_x: i32,
    screen_y: i32,
) {
    unsafe {
        let Ok(hmenu) = CreatePopupMenu() else {
            return;
        };

        let dict_label = if status.is_recording {
            "Stop Dictation"
        } else {
            "Start Dictation"
        };
        append_menu_item(hmenu, CMD_TOGGLE_DICTATION, dict_label, false);
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

        append_menu_item(
            hmenu,
            CMD_PRIVACY_LOCAL,
            "Privacy: Local Only",
            status.privacy_mode == PrivacyMode::LocalOnly,
        );
        append_menu_item(
            hmenu,
            CMD_PRIVACY_HYBRID,
            "Privacy: Hybrid Auto",
            status.privacy_mode == PrivacyMode::HybridAuto,
        );
        append_menu_item(
            hmenu,
            CMD_PRIVACY_CLOUD,
            "Privacy: Cloud Fast",
            status.privacy_mode == PrivacyMode::CloudFast,
        );
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

        append_menu_item(
            hmenu,
            CMD_TOGGLE_KEYBOARD,
            "Toggle Floating Keyboard",
            status.keyboard_visible,
        );
        let deb_label = if status.debouncer_enabled {
            "Pause Stuck-Key Guard"
        } else {
            "Resume Stuck-Key Guard"
        };
        append_menu_item(hmenu, CMD_TOGGLE_DEBOUNCER, deb_label, status.debouncer_enabled);
        append_menu_item(hmenu, CMD_UNDO_LAST, "Undo Last Dictation", false);
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());

        append_menu_item(hmenu, CMD_OPEN_SETTINGS, "Settings & API Keys...", false);
        append_menu_item(hmenu, CMD_OPEN_CONFIG_DIR, "Open Config Folder", false);
        let _ = AppendMenuW(hmenu, MF_SEPARATOR, 0, PCWSTR::null());
        append_menu_item(hmenu, CMD_EXIT, "Exit", false);

        let _ = SetForegroundWindow(tray_hwnd);
        let cmd = TrackPopupMenu(
            hmenu,
            TPM_RETURNCMD | TPM_NONOTIFY | TPM_RIGHTBUTTON | TPM_LEFTALIGN | TPM_BOTTOMALIGN,
            screen_x,
            screen_y,
            None,
            tray_hwnd,
            None,
        );
        let _ = PostMessageW(Some(tray_hwnd), WM_NULL, WPARAM(0), LPARAM(0));
        let _ = DestroyMenu(hmenu);

        let event = match cmd.0 as usize {
            CMD_TOGGLE_DICTATION => Some(UiEvent::ToggleDictation),
            CMD_PRIVACY_LOCAL => Some(UiEvent::SetPrivacyMode(PrivacyMode::LocalOnly)),
            CMD_PRIVACY_HYBRID => Some(UiEvent::SetPrivacyMode(PrivacyMode::HybridAuto)),
            CMD_PRIVACY_CLOUD => Some(UiEvent::SetPrivacyMode(PrivacyMode::CloudFast)),
            CMD_TOGGLE_KEYBOARD => Some(UiEvent::ToggleKeyboard),
            CMD_TOGGLE_DEBOUNCER => Some(UiEvent::ToggleDebouncer),
            CMD_UNDO_LAST => Some(UiEvent::UndoLastDictation),
            CMD_OPEN_SETTINGS => Some(UiEvent::OpenSettings),
            CMD_OPEN_CONFIG_DIR => Some(UiEvent::OpenConfigFolder),
            CMD_EXIT => Some(UiEvent::ExitApp),
            _ => None,
        };

        if let Some(ev) = event {
            send_ui_event(tx, wake_hwnd, ev);
        }
    }
}

unsafe extern "system" fn tray_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        if !cs.lpCreateParams.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            let inner = Rc::from_raw(cs.lpCreateParams as *const RefCell<TrayInner>);
            inner.borrow_mut().hwnd = hwnd;
            let _ = Rc::into_raw(inner);
        }
        return LRESULT(0);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<TrayInner>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    match msg {
        WM_TRAY_CALLBACK => {
            let sub_msg = (lparam.0 & 0xFFFF) as u32;
            let inner = &*ptr;
            if let Ok(guard) = inner.try_borrow() {
                if sub_msg == WM_RBUTTONUP {
                    let mut pt = POINT::default();
                    let _ = GetCursorPos(&mut pt);
                    show_context_menu(
                        hwnd,
                        guard.wake_hwnd,
                        &guard.tx,
                        &guard.status,
                        pt.x,
                        pt.y,
                    );
                } else if sub_msg == WM_LBUTTONDBLCLK {
                    send_ui_event(&guard.tx, guard.wake_hwnd, UiEvent::OpenSettings);
                }
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let rc = Rc::from_raw(ptr);
            drop(rc);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}
