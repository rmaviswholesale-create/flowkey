use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Sender;

use flowkey_core::config::KeyboardViewMode;
use flowkey_input::keyboard::{FloatingKeyboardModel, KeyAccent, KeyAction, KeyCap};
use windows::core::PCWSTR;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{ID2D1Factory, ID2D1HwndRenderTarget, D2D1_ROUNDED_RECT};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_WEIGHT_SEMI_BOLD, DWRITE_TEXT_ALIGNMENT_CENTER,
};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateRoundRectRgn, EndPaint, GetMonitorInfoW, InvalidateRect, MonitorFromPoint,
    SetWindowRgn, MONITORINFO, MONITOR_DEFAULTTONEAREST, PAINTSTRUCT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::{ReleaseCapture, SetCapture};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, GetCursorPos, GetWindowLongPtrW,
    GetWindowRect, KillTimer, RegisterClassExW, SetTimer, SetWindowLongPtrW, SetWindowPos,
    ShowWindow, CREATESTRUCTW, GWLP_USERDATA, HTCLIENT, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, SW_HIDE, SW_SHOWNOACTIVATE, WM_CREATE, WM_DESTROY, WM_DPICHANGED,
    WM_ERASEBKGND, WM_LBUTTONDOWN, WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST,
    WM_PAINT, WM_TIMER, WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

use crate::platform::inject::{send_unicode_text, send_vk, send_vk_chord};
use crate::platform::to_wide_null;
use crate::theme::{
    dpi_scale, CLOUD_BLUE, HYBRID_TEAL, KEY_ACTIVE, KEY_HOVER, KEY_SURFACE, RECORDING_CRIMSON,
    SURFACE_BG, SURFACE_BORDER, TEXT_MUTED, TEXT_PRIMARY,
};

use super::{
    create_d2d_factory, create_dwrite_factory, create_text_format, d2d_color, draw_text,
    make_hwnd_render_target, send_ui_event, window_dpi, UiEvent,
};

const REPEAT_DELAY_TIMER_ID: usize = 10;
const REPEAT_TICK_TIMER_ID: usize = 11;
const REPEAT_INITIAL_DELAY_MS: u32 = 460;
const REPEAT_INTERVAL_MS: u32 = 55;

struct KeyboardInner {
    hwnd: HWND,
    wake_hwnd: HWND,
    tx: Sender<UiEvent>,
    model: FloatingKeyboardModel,
    visible: bool,
    hover_idx: Option<usize>,
    pressed_idx: Option<usize>,
    dragging: bool,
    drag_offset_x: i32,
    drag_offset_y: i32,
    d2d_factory: ID2D1Factory,
    #[allow(dead_code)]
    dwrite_factory: IDWriteFactory,
    render_target: Option<ID2D1HwndRenderTarget>,
    fmt_key: IDWriteTextFormat,
    fmt_header: IDWriteTextFormat,
}

pub struct FloatingKeyboardWindow {
    hwnd: HWND,
    inner: Rc<RefCell<KeyboardInner>>,
}

impl FloatingKeyboardWindow {
    pub fn create(
        tx: Sender<UiEvent>,
        wake_hwnd: HWND,
        mode: KeyboardViewMode,
        initial_x: Option<i32>,
        initial_y: Option<i32>,
        visible: bool,
    ) -> Result<Self, String> {
        let d2d_factory = create_d2d_factory()?;
        let dwrite_factory = create_dwrite_factory()?;
        let fmt_key = create_text_format(
            &dwrite_factory,
            12.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;
        let fmt_header = create_text_format(
            &dwrite_factory,
            10.5,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;

        let model = FloatingKeyboardModel::new(mode);
        let (dip_w, dip_h) = model.dimensions();

        let inner = Rc::new(RefCell::new(KeyboardInner {
            hwnd: HWND::default(),
            wake_hwnd,
            tx,
            model,
            visible,
            hover_idx: None,
            pressed_idx: None,
            dragging: false,
            drag_offset_x: 0,
            drag_offset_y: 0,
            d2d_factory,
            dwrite_factory,
            render_target: None,
            fmt_key,
            fmt_header,
        }));

        let class_name = to_wide_null("FlowKeyFloatingKeyboard");
        let title = to_wide_null("FlowKey Keyboard");

        unsafe {
            let hinst = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| format!("GetModuleHandleW: {e}"))?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(keyboard_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let raw_ptr = Rc::into_raw(Rc::clone(&inner)) as *const core::ffi::c_void;
            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP,
                0,
                0,
                dip_w as i32,
                dip_h as i32,
                None,
                None,
                Some(hinst.into()),
                Some(raw_ptr),
            )
            .map_err(|e| format!("CreateWindowExW(Keyboard): {e}"))?;

            let dpi = window_dpi(hwnd);
            let w_px = dpi_scale(dip_w, dpi);
            let h_px = dpi_scale(dip_h, dpi);
            let (sx, sy) = default_kb_position(initial_x, initial_y, w_px, h_px);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                sx,
                sy,
                w_px,
                h_px,
                SWP_NOACTIVATE,
            );
            apply_kb_region(hwnd, w_px, h_px, dpi);
            if visible {
                let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
            }

            Ok(Self { hwnd, inner })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn is_visible(&self) -> bool {
        self.inner.borrow().visible
    }

    pub fn set_visible(&self, visible: bool) {
        self.inner.borrow_mut().visible = visible;
        unsafe {
            let _ = ShowWindow(
                self.hwnd,
                if visible { SW_SHOWNOACTIVATE } else { SW_HIDE },
            );
            if visible {
                let _ = InvalidateRect(Some(self.hwnd), None, false);
            }
        }
    }

    pub fn set_mode(&self, mode: KeyboardViewMode) {
        let mut inner = self.inner.borrow_mut();
        inner.model.set_mode(mode);
        let (dip_w, dip_h) = inner.model.dimensions();
        inner.hover_idx = None;
        inner.pressed_idx = None;
        drop(inner);

        let dpi = window_dpi(self.hwnd);
        let w_px = dpi_scale(dip_w, dpi);
        let h_px = dpi_scale(dip_h, dpi);
        unsafe {
            let mut rc = RECT::default();
            let _ = GetWindowRect(self.hwnd, &mut rc);
            let (cx, cy) = default_kb_position(Some(rc.left), Some(rc.top), w_px, h_px);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOPMOST),
                cx,
                cy,
                w_px,
                h_px,
                SWP_NOACTIVATE,
            );
            apply_kb_region(self.hwnd, w_px, h_px, dpi);
            if let Some(rt) = &self.inner.borrow().render_target {
                let _ = rt.Resize(&D2D_SIZE_U {
                    width: w_px.max(1) as u32,
                    height: h_px.max(1) as u32,
                });
            }
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub fn mode(&self) -> KeyboardViewMode {
        self.inner.borrow().model.mode()
    }
}

impl Drop for FloatingKeyboardWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn default_kb_position(x: Option<i32>, y: Option<i32>, w: i32, h: i32) -> (i32, i32) {
    let pt = POINT {
        x: x.unwrap_or(0),
        y: y.unwrap_or(0),
    };
    let work = monitor_work_area(pt);
    let px = match x {
        Some(vx) => vx.clamp(work.left, (work.right - w).max(work.left)),
        None => work.left + ((work.right - work.left) - w) / 2,
    };
    let py = match y {
        Some(vy) => vy.clamp(work.top, (work.bottom - h).max(work.top)),
        None => (work.bottom - h - 72).max(work.top),
    };
    (px, py)
}

fn monitor_work_area(pt: POINT) -> RECT {
    unsafe {
        let hmon = MonitorFromPoint(pt, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        if GetMonitorInfoW(hmon, &mut mi).as_bool() {
            mi.rcWork
        } else {
            RECT {
                left: 0,
                top: 0,
                right: 1366,
                bottom: 728,
            }
        }
    }
}

fn apply_kb_region(hwnd: HWND, w_px: i32, h_px: i32, dpi: u32) {
    let rad = dpi_scale(14.0, dpi).max(8) * 2;
    unsafe {
        let rgn = CreateRoundRectRgn(0, 0, w_px + 1, h_px + 1, rad, rad);
        if !rgn.0.is_null() {
            let _ = SetWindowRgn(hwnd, Some(rgn), true);
        }
    }
}

fn px_to_dip(px: i32, dpi: u32) -> f32 {
    px as f32 * 96.0 / dpi.max(96) as f32
}

fn coords_from_lparam(lparam: LPARAM) -> (i32, i32) {
    let x = (lparam.0 & 0xFFFF) as i16 as i32;
    let y = ((lparam.0 >> 16) & 0xFFFF) as i16 as i32;
    (x, y)
}

fn dispatch_key_actions(actions: Vec<KeyAction>, tx: &Sender<UiEvent>, wake_hwnd: HWND) {
    for action in actions {
        match action {
            KeyAction::Unicode(ch) => {
                let mut buf = [0u8; 4];
                let s = ch.encode_utf8(&mut buf);
                let _ = send_unicode_text(s);
            }
            KeyAction::VirtualKey(vk) => {
                let _ = send_vk(vk);
            }
            KeyAction::Chord { modifiers, vk } => {
                let _ = send_vk_chord(&modifiers, vk);
            }
            KeyAction::SwitchMode(mode) => {
                send_ui_event(tx, wake_hwnd, UiEvent::SetKeyboardMode(mode));
            }
            KeyAction::ToggleDictation => {
                send_ui_event(tx, wake_hwnd, UiEvent::ToggleDictation);
            }
            KeyAction::UndoLast => {
                send_ui_event(tx, wake_hwnd, UiEvent::UndoLastDictation);
            }
            KeyAction::CloseKeyboard => {
                send_ui_event(tx, wake_hwnd, UiEvent::ToggleKeyboard);
            }
            KeyAction::ToggleShift
            | KeyAction::ToggleCaps
            | KeyAction::ToggleCtrl
            | KeyAction::ToggleAlt => {}
        }
    }
}

unsafe extern "system" fn keyboard_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        if !cs.lpCreateParams.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            let inner = Rc::from_raw(cs.lpCreateParams as *const RefCell<KeyboardInner>);
            inner.borrow_mut().hwnd = hwnd;
            let _ = Rc::into_raw(inner);
        }
        return LRESULT(0);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<KeyboardInner>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    match msg {
        WM_MOUSEACTIVATE => LRESULT(MA_NOACTIVATE as isize),
        WM_NCHITTEST => LRESULT(HTCLIENT as isize),
        WM_ERASEBKGND => LRESULT(1),
        WM_DPICHANGED => {
            let new_dpi = (wparam.0 & 0xFFFF) as u32;
            let suggested = &*(lparam.0 as *const RECT);
            let inner = &*ptr;
            if let Ok(guard) = inner.try_borrow() {
                let (dip_w, dip_h) = guard.model.dimensions();
                let w_px = dpi_scale(dip_w, new_dpi);
                let h_px = dpi_scale(dip_h, new_dpi);
                let _ = SetWindowPos(
                    hwnd,
                    Some(HWND_TOPMOST),
                    suggested.left,
                    suggested.top,
                    w_px,
                    h_px,
                    SWP_NOACTIVATE | SWP_NOZORDER,
                );
                apply_kb_region(hwnd, w_px, h_px, new_dpi);
                if let Some(rt) = &guard.render_target {
                    rt.SetDpi(new_dpi as f32, new_dpi as f32);
                    let _ = rt.Resize(&D2D_SIZE_U {
                        width: w_px.max(1) as u32,
                        height: h_px.max(1) as u32,
                    });
                }
            }
            let _ = InvalidateRect(Some(hwnd), None, false);
            LRESULT(0)
        }
        WM_TIMER => {
            let inner = &*ptr;
            if let Ok(mut guard) = inner.try_borrow_mut() {
                if wparam.0 == REPEAT_DELAY_TIMER_ID {
                    let _ = KillTimer(Some(hwnd), REPEAT_DELAY_TIMER_ID);
                    if guard.pressed_idx.is_some() {
                        SetTimer(Some(hwnd), REPEAT_TICK_TIMER_ID, REPEAT_INTERVAL_MS, None);
                    }
                }
                if wparam.0 == REPEAT_DELAY_TIMER_ID || wparam.0 == REPEAT_TICK_TIMER_ID {
                    if let Some(idx) = guard.pressed_idx {
                        let repeatable = guard
                            .model
                            .keys()
                            .get(idx)
                            .is_some_and(|k| k.repeatable);
                        if repeatable {
                            let actions = guard.model.press_key(idx);
                            let tx = guard.tx.clone();
                            let wake = guard.wake_hwnd;
                            dispatch_key_actions(actions, &tx, wake);
                        }
                    }
                }
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let inner = &*ptr;
            let mut repaint = false;
            if let Ok(mut guard) = inner.try_borrow_mut() {
                if guard.dragging {
                    let mut cur = POINT::default();
                    if GetCursorPos(&mut cur).is_ok() {
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            cur.x - guard.drag_offset_x,
                            cur.y - guard.drag_offset_y,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                    }
                } else {
                    let (px, py) = coords_from_lparam(lparam);
                    let dpi = window_dpi(hwnd);
                    let idx = guard
                        .model
                        .hit_test(px_to_dip(px, dpi), px_to_dip(py, dpi));
                    if idx != guard.hover_idx {
                        guard.hover_idx = idx;
                        repaint = true;
                    }
                }
            }
            if repaint {
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_LBUTTONDOWN => {
            let inner = &*ptr;
            let (px, py) = coords_from_lparam(lparam);
            let dpi = window_dpi(hwnd);
            let dip_x = px_to_dip(px, dpi);
            let dip_y = px_to_dip(py, dpi);

            if let Ok(mut guard) = inner.try_borrow_mut() {
                let idx = guard.model.hit_test(dip_x, dip_y);
                if idx.is_none() {
                    let mut cur = POINT::default();
                    let mut rc = RECT::default();
                    if GetCursorPos(&mut cur).is_ok() && GetWindowRect(hwnd, &mut rc).is_ok() {
                        guard.dragging = true;
                        guard.drag_offset_x = cur.x - rc.left;
                        guard.drag_offset_y = cur.y - rc.top;
                        SetCapture(hwnd);
                    }
                } else if let Some(i) = idx {
                    let prev_mode = guard.model.mode();
                    let repeatable = guard.model.keys().get(i).is_some_and(|k| k.repeatable);
                    guard.pressed_idx = Some(i);
                    SetCapture(hwnd);
                    let actions = guard.model.press_key(i);
                    let mode_changed = guard.model.mode() != prev_mode;
                    let tx = guard.tx.clone();
                    let wake = guard.wake_hwnd;
                    dispatch_key_actions(actions, &tx, wake);
                    if !mode_changed && repeatable {
                        SetTimer(
                            Some(hwnd),
                            REPEAT_DELAY_TIMER_ID,
                            REPEAT_INITIAL_DELAY_MS,
                            None,
                        );
                    }
                    drop(guard);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let inner = &*ptr;
            let _ = KillTimer(Some(hwnd), REPEAT_DELAY_TIMER_ID);
            let _ = KillTimer(Some(hwnd), REPEAT_TICK_TIMER_ID);

            if let Ok(mut guard) = inner.try_borrow_mut() {
                let was_dragging = guard.dragging;
                let was_pressed = guard.pressed_idx.take().is_some();
                guard.dragging = false;
                if was_dragging || was_pressed {
                    let _ = ReleaseCapture();
                }
                if was_dragging {
                    let mut rc = RECT::default();
                    if GetWindowRect(hwnd, &mut rc).is_ok() {
                        let w = rc.right - rc.left;
                        let h = rc.bottom - rc.top;
                        let (sx, sy) = default_kb_position(Some(rc.left), Some(rc.top), w, h);
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            sx,
                            sy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                        send_ui_event(&guard.tx, guard.wake_hwnd, UiEvent::KeyboardMoved { x: sx, y: sy });
                    }
                } else if was_pressed {
                    drop(guard);
                    let _ = InvalidateRect(Some(hwnd), None, false);
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let inner = &*ptr;
            if let Ok(mut guard) = inner.try_borrow_mut() {
                paint_keyboard(&mut guard);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => {
            let _ = KillTimer(Some(hwnd), REPEAT_DELAY_TIMER_ID);
            let _ = KillTimer(Some(hwnd), REPEAT_TICK_TIMER_ID);
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let rc = Rc::from_raw(ptr);
            drop(rc);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn paint_keyboard(inner: &mut KeyboardInner) {
    if inner.render_target.is_none() {
        let mut rc = RECT::default();
        let _ = GetClientRect(inner.hwnd, &mut rc);
        let w = (rc.right - rc.left).max(1) as u32;
        let h = (rc.bottom - rc.top).max(1) as u32;
        if let Ok(rt) = make_hwnd_render_target(&inner.d2d_factory, inner.hwnd, w, h) {
            inner.render_target = Some(rt);
        }
    }
    let Some(rt) = inner.render_target.clone() else {
        return;
    };

    let (dip_w, dip_h) = inner.model.dimensions();

    rt.BeginDraw();
    rt.Clear(Some(&d2d_color(SURFACE_BG)));

    let outer = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: 1.0,
            top: 1.0,
            right: dip_w - 1.0,
            bottom: dip_h - 1.0,
        },
        radiusX: 12.0,
        radiusY: 12.0,
    };
    if let Ok(border_brush) = rt.CreateSolidColorBrush(&d2d_color(SURFACE_BORDER), None) {
        rt.DrawRoundedRectangle(&outer, &border_brush, 1.5, None);
    }

    let b_surface = rt.CreateSolidColorBrush(&d2d_color(KEY_SURFACE), None).ok();
    let b_hover = rt.CreateSolidColorBrush(&d2d_color(KEY_HOVER), None).ok();
    let b_active = rt.CreateSolidColorBrush(&d2d_color(KEY_ACTIVE), None).ok();
    let b_teal = rt
        .CreateSolidColorBrush(&d2d_color(HYBRID_TEAL.with_alpha(0.28)), None)
        .ok();
    let b_blue = rt
        .CreateSolidColorBrush(&d2d_color(CLOUD_BLUE.with_alpha(0.24)), None)
        .ok();
    let b_crimson = rt
        .CreateSolidColorBrush(&d2d_color(RECORDING_CRIMSON.with_alpha(0.28)), None)
        .ok();
    let b_border = rt.CreateSolidColorBrush(&d2d_color(SURFACE_BORDER), None).ok();
    let b_text = rt.CreateSolidColorBrush(&d2d_color(TEXT_PRIMARY), None).ok();
    let b_muted = rt.CreateSolidColorBrush(&d2d_color(TEXT_MUTED), None).ok();

    let keys: &[KeyCap] = inner.model.keys();
    for (idx, cap) in keys.iter().enumerate() {
        let is_pressed = inner.pressed_idx == Some(idx) || cap.active;
        let is_hover = inner.hover_idx == Some(idx);

        let fill = if is_pressed {
            b_active.as_ref()
        } else if is_hover {
            b_hover.as_ref()
        } else {
            match cap.accent {
                KeyAccent::Primary | KeyAccent::SpaceRescue => b_teal.as_ref(),
                KeyAccent::Accent => b_blue.as_ref(),
                KeyAccent::Danger => b_crimson.as_ref(),
                KeyAccent::Modifier | KeyAccent::Normal => b_surface.as_ref(),
            }
        };

        let rr = D2D1_ROUNDED_RECT {
            rect: D2D_RECT_F {
                left: cap.x,
                top: cap.y,
                right: cap.x + cap.w,
                bottom: cap.y + cap.h,
            },
            radiusX: 6.0,
            radiusY: 6.0,
        };
        if let Some(b) = fill {
            rt.FillRoundedRectangle(&rr, b);
        }
        if let Some(ref b) = b_border {
            rt.DrawRoundedRectangle(&rr, b, 1.0, None);
        }

        let fmt = if cap.h <= 26.0 {
            &inner.fmt_header
        } else {
            &inner.fmt_key
        };
        let text_brush = if matches!(cap.accent, KeyAccent::Modifier) && !cap.active {
            b_muted.as_ref()
        } else {
            b_text.as_ref()
        };
        if let Some(tb) = text_brush {
            draw_text(&rt, &cap.label, fmt, rr.rect, tb);
        }
    }

    if let Err(err) = rt.EndDraw(None, None) {
        if err.code() == D2DERR_RECREATE_TARGET {
            inner.render_target = None;
        }
    }
}
