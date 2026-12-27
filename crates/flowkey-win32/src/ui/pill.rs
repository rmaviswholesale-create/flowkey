use std::cell::RefCell;
use std::rc::Rc;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::Sender;
use std::sync::Arc;
use std::time::Instant;

use flowkey_core::config::PrivacyMode;
use flowkey_core::state::AppState;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{D2DERR_RECREATE_TARGET, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D_RECT_F, D2D_SIZE_U};
use windows::Win32::Graphics::Direct2D::{
    ID2D1Factory, ID2D1HwndRenderTarget, D2D1_ELLIPSE, D2D1_ROUNDED_RECT,
};
use windows::Win32::Graphics::DirectWrite::{
    IDWriteFactory, IDWriteTextFormat, DWRITE_FONT_WEIGHT_BOLD, DWRITE_FONT_WEIGHT_SEMI_BOLD,
    DWRITE_TEXT_ALIGNMENT_CENTER,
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
    CREATESTRUCTW, GWLP_USERDATA, HTCLIENT, HWND_TOPMOST, MA_NOACTIVATE, SWP_NOACTIVATE,
    SWP_NOSIZE, SWP_NOZORDER, WM_CREATE, WM_DESTROY, WM_DPICHANGED, WM_ERASEBKGND, WM_LBUTTONDOWN,
    WM_LBUTTONUP, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST, WM_PAINT, WM_RBUTTONUP, WM_TIMER,
    WNDCLASSEXW, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP, WS_VISIBLE,
};

use crate::platform::kb_hook::{WM_FLOWKEY_HOTKEY_DOWN, WM_FLOWKEY_HOTKEY_UP};
use crate::platform::to_wide_null;
use crate::theme::{
    dpi_scale, privacy_badge_color, PillLayout, PillZone, WaveformBuffer, CLOUD_BLUE, HYBRID_TEAL,
    KEY_ACTIVE, KEY_HOVER, KEY_SURFACE, RECORDING_CRIMSON, SURFACE_BG, SURFACE_BORDER, TEXT_MUTED,
    TEXT_PRIMARY,
};

use super::{
    create_d2d_factory, create_dwrite_factory, create_text_format, d2d_color, d2d_rect, draw_text,
    make_hwnd_render_target, send_ui_event, window_dpi, UiEvent,
};

const ANIM_TIMER_ID: usize = 1;
const ANIM_INTERVAL_MS: u32 = 33; // ~30 fps ONLY while Recording/Transcribing

#[derive(Debug, Clone)]
pub struct PillViewModel {
    pub app_state: AppState,
    pub privacy_mode: PrivacyMode,
    pub sensitive_active: bool,
    pub keyboard_visible: bool,
    pub command_mode: bool,
    pub hold_to_talk_ms: u64,
    pub anim_tick: u32,
}

struct PillInner {
    hwnd: HWND,
    tx: Sender<UiEvent>,
    layout: PillLayout,
    view: PillViewModel,
    waveform: WaveformBuffer,
    live_rms: Option<Arc<AtomicU32>>,
    hover_zone: Option<PillZone>,
    mic_press_at: Option<Instant>,
    mic_started_on_down: bool,
    hotkey_press_at: Option<Instant>,
    dragging: bool,
    drag_offset_x: i32,
    drag_offset_y: i32,
    timer_running: bool,
    d2d_factory: ID2D1Factory,
    #[allow(dead_code)]
    dwrite_factory: IDWriteFactory,
    render_target: Option<ID2D1HwndRenderTarget>,
    fmt_badge: IDWriteTextFormat,
    fmt_icon: IDWriteTextFormat,
}

pub struct PillWindow {
    hwnd: HWND,
    inner: Rc<RefCell<PillInner>>,
}

impl PillWindow {
    pub fn create(
        tx: Sender<UiEvent>,
        initial_x: Option<i32>,
        initial_y: Option<i32>,
        initial_view: PillViewModel,
    ) -> Result<Self, String> {
        let d2d_factory = create_d2d_factory()?;
        let dwrite_factory = create_dwrite_factory()?;
        let fmt_badge = create_text_format(
            &dwrite_factory,
            10.5,
            DWRITE_FONT_WEIGHT_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;
        let fmt_icon = create_text_format(
            &dwrite_factory,
            11.0,
            DWRITE_FONT_WEIGHT_SEMI_BOLD,
            DWRITE_TEXT_ALIGNMENT_CENTER,
        )?;

        let inner = Rc::new(RefCell::new(PillInner {
            hwnd: HWND::default(),
            tx,
            layout: PillLayout::new(),
            view: initial_view,
            waveform: WaveformBuffer::new(),
            live_rms: None,
            hover_zone: None,
            mic_press_at: None,
            mic_started_on_down: false,
            hotkey_press_at: None,
            dragging: false,
            drag_offset_x: 0,
            drag_offset_y: 0,
            timer_running: false,
            d2d_factory,
            dwrite_factory,
            render_target: None,
            fmt_badge,
            fmt_icon,
        }));

        let class_name = to_wide_null("FlowKeyPillWindow");
        let title = to_wide_null("FlowKey");

        unsafe {
            let hinst = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| format!("GetModuleHandleW: {e}"))?;

            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(pill_wnd_proc),
                hInstance: hinst.into(),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let (x, y) = default_or_clamped_position(initial_x, initial_y, 286, 44);
            let raw_ptr = Rc::into_raw(Rc::clone(&inner)) as *const core::ffi::c_void;

            let hwnd = CreateWindowExW(
                WS_EX_TOPMOST | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW,
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_POPUP | WS_VISIBLE,
                x,
                y,
                286,
                44,
                None,
                None,
                Some(hinst.into()),
                Some(raw_ptr),
            )
            .map_err(|e| format!("CreateWindowExW(Pill): {e}"))?;

            // Resize to monitor DPI after HWND exists
            let dpi = window_dpi(hwnd);
            let w_px = dpi_scale(PillLayout::PILL_WIDTH, dpi);
            let h_px = dpi_scale(PillLayout::PILL_HEIGHT, dpi);
            let (sx, sy) = default_or_clamped_position(initial_x, initial_y, w_px, h_px);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                sx,
                sy,
                w_px,
                h_px,
                SWP_NOACTIVATE,
            );
            apply_capsule_region(hwnd, w_px, h_px, dpi);

            Ok(Self { hwnd, inner })
        }
    }

    pub fn hwnd(&self) -> HWND {
        self.hwnd
    }

    pub fn update_state(&self, view: PillViewModel) {
        let mut inner = self.inner.borrow_mut();
        let active = matches!(
            view.app_state,
            AppState::Recording { .. } | AppState::Transcribing { .. }
        );
        if active && !inner.timer_running {
            unsafe {
                SetTimer(Some(self.hwnd), ANIM_TIMER_ID, ANIM_INTERVAL_MS, None);
            }
            inner.timer_running = true;
        } else if !active && inner.timer_running {
            unsafe {
                let _ = KillTimer(Some(self.hwnd), ANIM_TIMER_ID);
            }
            inner.timer_running = false;
            inner.waveform.clear();
        }
        inner.view = view;
        drop(inner);
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub fn push_waveform_level(&self, level: f32) {
        let mut inner = self.inner.borrow_mut();
        inner.waveform.push(level);
        inner.view.anim_tick = inner.view.anim_tick.wrapping_add(1);
    }

    pub fn set_live_rms_handle(&self, handle: Option<Arc<AtomicU32>>) {
        self.inner.borrow_mut().live_rms = handle;
    }

    pub fn repaint(&self) {
        unsafe {
            let _ = InvalidateRect(Some(self.hwnd), None, false);
        }
    }

    pub fn position(&self) -> (i32, i32) {
        let mut rc = RECT::default();
        unsafe {
            let _ = GetWindowRect(self.hwnd, &mut rc);
        }
        (rc.left, rc.top)
    }
}

impl Drop for PillWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn default_or_clamped_position(
    x: Option<i32>,
    y: Option<i32>,
    w: i32,
    h: i32,
) -> (i32, i32) {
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
        None => (work.bottom - h - 18).max(work.top),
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

fn apply_capsule_region(hwnd: HWND, w_px: i32, h_px: i32, dpi: u32) {
    let radius = dpi_scale(22.0, dpi).max(8) * 2;
    unsafe {
        let rgn = CreateRoundRectRgn(0, 0, w_px + 1, h_px + 1, radius, radius);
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

unsafe extern "system" fn pill_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        if !cs.lpCreateParams.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            let inner = Rc::from_raw(cs.lpCreateParams as *const RefCell<PillInner>);
            inner.borrow_mut().hwnd = hwnd;
            let _ = Rc::into_raw(inner); // keep Rc alive via GWLP_USERDATA until WM_DESTROY
        }
        return LRESULT(0);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<PillInner>;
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
            let w_px = dpi_scale(PillLayout::PILL_WIDTH, new_dpi);
            let h_px = dpi_scale(PillLayout::PILL_HEIGHT, new_dpi);
            let _ = SetWindowPos(
                hwnd,
                Some(HWND_TOPMOST),
                suggested.left,
                suggested.top,
                w_px,
                h_px,
                SWP_NOACTIVATE | SWP_NOZORDER,
            );
            apply_capsule_region(hwnd, w_px, h_px, new_dpi);
            let inner = &*ptr;
            if let Ok(guard) = inner.try_borrow() {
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
            if wparam.0 == ANIM_TIMER_ID {
                let inner = &*ptr;
                if let Ok(mut guard) = inner.try_borrow_mut() {
                    guard.view.anim_tick = guard.view.anim_tick.wrapping_add(1);
                    if matches!(guard.view.app_state, AppState::Recording { .. }) {
                        let level = guard
                            .live_rms
                            .as_ref()
                            .map(|a| (f32::from_bits(a.load(Ordering::Relaxed)) * 6.5).clamp(0.06, 1.0))
                            .unwrap_or(0.08);
                        guard.waveform.push(level);
                    }
                }
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            LRESULT(0)
        }
        WM_MOUSEMOVE => {
            let inner = &*ptr;
            let mut should_repaint = false;
            if let Ok(mut guard) = inner.try_borrow_mut() {
                if guard.dragging {
                    let mut cur = POINT::default();
                    if GetCursorPos(&mut cur).is_ok() {
                        let new_x = cur.x - guard.drag_offset_x;
                        let new_y = cur.y - guard.drag_offset_y;
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            new_x,
                            new_y,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                    }
                } else {
                    let (px, py) = coords_from_lparam(lparam);
                    let dpi = window_dpi(hwnd);
                    let zone = guard
                        .layout
                        .hit_test(px_to_dip(px, dpi), px_to_dip(py, dpi));
                    if zone != guard.hover_zone {
                        guard.hover_zone = zone;
                        should_repaint = true;
                    }
                }
            }
            if should_repaint {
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
                let zone = guard.layout.hit_test(dip_x, dip_y);
                match zone {
                    Some(PillZone::DragHandle) | None => {
                        let mut cur = POINT::default();
                        let mut rc = RECT::default();
                        if GetCursorPos(&mut cur).is_ok() && GetWindowRect(hwnd, &mut rc).is_ok() {
                            guard.dragging = true;
                            guard.drag_offset_x = cur.x - rc.left;
                            guard.drag_offset_y = cur.y - rc.top;
                            SetCapture(hwnd);
                        }
                    }
                    Some(PillZone::MicButton) => {
                        guard.mic_press_at = Some(Instant::now());
                        guard.mic_started_on_down = guard.view.app_state == AppState::Idle;
                        SetCapture(hwnd);
                        if guard.mic_started_on_down {
                            send_ui_event(&guard.tx, hwnd, UiEvent::StartDictation);
                        }
                    }
                    Some(PillZone::PrivacyToggle) => {
                        send_ui_event(&guard.tx, hwnd, UiEvent::CyclePrivacyMode);
                    }
                    Some(PillZone::KeyboardToggle) => {
                        send_ui_event(&guard.tx, hwnd, UiEvent::ToggleKeyboard);
                    }
                    Some(PillZone::CommandToggle) => {
                        send_ui_event(&guard.tx, hwnd, UiEvent::ToggleCommandMode);
                    }
                    Some(PillZone::MenuButton) => {
                        let mut rc = RECT::default();
                        let _ = GetWindowRect(hwnd, &mut rc);
                        send_ui_event(
                            &guard.tx,
                            hwnd,
                            UiEvent::OpenQuickMenu {
                                screen_x: rc.right - 20,
                                screen_y: rc.top,
                            },
                        );
                    }
                }
            }
            LRESULT(0)
        }
        WM_LBUTTONUP => {
            let inner = &*ptr;
            if let Ok(mut guard) = inner.try_borrow_mut() {
                if guard.dragging {
                    guard.dragging = false;
                    let _ = ReleaseCapture();
                    let mut rc = RECT::default();
                    if GetWindowRect(hwnd, &mut rc).is_ok() {
                        let w = rc.right - rc.left;
                        let h = rc.bottom - rc.top;
                        let work = monitor_work_area(POINT {
                            x: rc.left + w / 2,
                            y: rc.top + h / 2,
                        });
                        let mut sx = rc.left.clamp(work.left, (work.right - w).max(work.left));
                        let mut sy = rc.top.clamp(work.top, (work.bottom - h).max(work.top));
                        // Edge snap within 16 px
                        if (sx - work.left).abs() < 16 {
                            sx = work.left;
                        } else if (work.right - (sx + w)).abs() < 16 {
                            sx = work.right - w;
                        }
                        if (sy - work.top).abs() < 16 {
                            sy = work.top;
                        } else if (work.bottom - (sy + h)).abs() < 16 {
                            sy = work.bottom - h;
                        }
                        let _ = SetWindowPos(
                            hwnd,
                            Some(HWND_TOPMOST),
                            sx,
                            sy,
                            0,
                            0,
                            SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOZORDER,
                        );
                        send_ui_event(&guard.tx, hwnd, UiEvent::PillMoved { x: sx, y: sy });
                    }
                } else if let Some(pressed_at) = guard.mic_press_at.take() {
                    let _ = ReleaseCapture();
                    let started_here = guard.mic_started_on_down;
                    guard.mic_started_on_down = false;
                    let held_ms = pressed_at.elapsed().as_millis() as u64;
                    if started_here {
                        if held_ms >= guard.view.hold_to_talk_ms {
                            send_ui_event(&guard.tx, hwnd, UiEvent::StopDictation);
                        }
                    } else if matches!(guard.view.app_state, AppState::Recording { .. }) {
                        send_ui_event(&guard.tx, hwnd, UiEvent::StopDictation);
                    }
                }
            }
            LRESULT(0)
        }
        WM_RBUTTONUP => {
            let inner = &*ptr;
            if let Ok(guard) = inner.try_borrow() {
                let mut cur = POINT::default();
                let _ = GetCursorPos(&mut cur);
                send_ui_event(
                    &guard.tx,
                    hwnd,
                    UiEvent::OpenQuickMenu {
                        screen_x: cur.x,
                        screen_y: cur.y,
                    },
                );
            }
            LRESULT(0)
        }
        WM_FLOWKEY_HOTKEY_DOWN => {
            let inner = &*ptr;
            if let Ok(mut guard) = inner.try_borrow_mut() {
                if guard.hotkey_press_at.is_none() {
                    guard.hotkey_press_at = Some(Instant::now());
                    match guard.view.app_state {
                        AppState::Idle => {
                            send_ui_event(&guard.tx, hwnd, UiEvent::StartDictation);
                        }
                        AppState::Recording { .. } => {
                            send_ui_event(&guard.tx, hwnd, UiEvent::StopDictation);
                        }
                        _ => {}
                    }
                }
            }
            LRESULT(0)
        }
        WM_FLOWKEY_HOTKEY_UP => {
            let inner = &*ptr;
            if let Ok(mut guard) = inner.try_borrow_mut() {
                if let Some(pressed_at) = guard.hotkey_press_at.take() {
                    let held_ms = pressed_at.elapsed().as_millis() as u64;
                    if held_ms >= guard.view.hold_to_talk_ms
                        && matches!(guard.view.app_state, AppState::Recording { .. })
                    {
                        send_ui_event(&guard.tx, hwnd, UiEvent::StopDictation);
                    }
                }
            }
            LRESULT(0)
        }
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            BeginPaint(hwnd, &mut ps);
            let inner = &*ptr;
            if let Ok(mut guard) = inner.try_borrow_mut() {
                paint_pill(&mut guard);
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_DESTROY => {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            let rc = Rc::from_raw(ptr);
            if rc.borrow().timer_running {
                let _ = KillTimer(Some(hwnd), ANIM_TIMER_ID);
            }
            drop(rc);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wparam, lparam),
    }
}

unsafe fn paint_pill(inner: &mut PillInner) {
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

    rt.BeginDraw();
    rt.Clear(Some(&d2d_color(SURFACE_BG)));

    let outer = D2D1_ROUNDED_RECT {
        rect: D2D_RECT_F {
            left: 1.0,
            top: 1.0,
            right: PillLayout::PILL_WIDTH - 1.0,
            bottom: PillLayout::PILL_HEIGHT - 1.0,
        },
        radiusX: 21.0,
        radiusY: 21.0,
    };

    let border_color = match inner.view.app_state {
        AppState::Recording { .. } => RECORDING_CRIMSON,
        AppState::Transcribing { .. } => CLOUD_BLUE,
        _ => SURFACE_BORDER,
    };
    if let Ok(bg_brush) = rt.CreateSolidColorBrush(&d2d_color(SURFACE_BG), None) {
        rt.FillRoundedRectangle(&outer, &bg_brush);
    }
    if let Ok(border_brush) = rt.CreateSolidColorBrush(&d2d_color(border_color), None) {
        rt.DrawRoundedRectangle(&outer, &border_brush, 1.5, None);
    }

    let brush_text = rt.CreateSolidColorBrush(&d2d_color(TEXT_PRIMARY), None).ok();
    let brush_muted = rt.CreateSolidColorBrush(&d2d_color(TEXT_MUTED), None).ok();
    let brush_hover = rt.CreateSolidColorBrush(&d2d_color(KEY_HOVER), None).ok();
    let brush_surface = rt.CreateSolidColorBrush(&d2d_color(KEY_SURFACE), None).ok();
    let brush_active = rt.CreateSolidColorBrush(&d2d_color(KEY_ACTIVE), None).ok();
    let brush_rec = rt.CreateSolidColorBrush(&d2d_color(RECORDING_CRIMSON), None).ok();

    // 1. Drag handle (6 dots)
    let drag_rect = inner.layout.zone_rect(PillZone::DragHandle);
    if let Some(ref b) = brush_muted {
        for row in 0..3 {
            for col in 0..2 {
                let cx = drag_rect.x + 6.0 + col as f32 * 5.0;
                let cy = drag_rect.y + 9.0 + row as f32 * 7.0;
                let mut ell = D2D1_ELLIPSE::default();
                ell.point.X = cx;
                ell.point.Y = cy;
                ell.radiusX = 1.3;
                ell.radiusY = 1.3;
                rt.FillEllipse(&ell, b);
            }
        }
    }

    // 2. Mic / Waveform button
    let mic_rect = inner.layout.zone_rect(PillZone::MicButton);
    let mic_bg = if matches!(inner.view.app_state, AppState::Recording { .. }) {
        rt.CreateSolidColorBrush(&d2d_color(RECORDING_CRIMSON.with_alpha(0.22)), None)
            .ok()
    } else if inner.hover_zone == Some(PillZone::MicButton) {
        brush_hover.clone()
    } else {
        brush_surface.clone()
    };
    if let Some(ref b) = mic_bg {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: d2d_rect(mic_rect),
                radiusX: 16.0,
                radiusY: 16.0,
            },
            b,
        );
    }

    match inner.view.app_state {
        AppState::Recording { .. } => {
            if let Some(ref b) = brush_rec {
                let bars = inner.waveform.bars();
                let bar_w = 3.0;
                let gap = 1.5;
                let start_x = mic_rect.x + 7.0;
                let mid_y = mic_rect.y + mic_rect.h * 0.5;
                for (i, &lvl) in bars.iter().enumerate() {
                    let h = (4.0 + lvl * 20.0).min(24.0);
                    let x = start_x + i as f32 * (bar_w + gap);
                    let r = D2D1_ROUNDED_RECT {
                        rect: D2D_RECT_F {
                            left: x,
                            top: mid_y - h * 0.5,
                            right: x + bar_w,
                            bottom: mid_y + h * 0.5,
                        },
                        radiusX: 1.5,
                        radiusY: 1.5,
                    };
                    rt.FillRoundedRectangle(&r, b);
                }
            }
        }
        AppState::Transcribing { .. } => {
            if let Ok(b) = rt.CreateSolidColorBrush(&d2d_color(HYBRID_TEAL), None) {
                let phase = (inner.view.anim_tick / 5) % 3;
                for i in 0..3 {
                    let r = if i == phase { 3.5 } else { 2.2 };
                    let mut ell = D2D1_ELLIPSE::default();
                    ell.point.X = mic_rect.x + 28.0 + i as f32 * 14.0;
                    ell.point.Y = mic_rect.y + mic_rect.h * 0.5;
                    ell.radiusX = r;
                    ell.radiusY = r;
                    rt.FillEllipse(&ell, &b);
                }
            }
        }
        _ => {
            if let Some(ref b) = brush_rec {
                let mut ell = D2D1_ELLIPSE::default();
                ell.point.X = mic_rect.x + 18.0;
                ell.point.Y = mic_rect.y + mic_rect.h * 0.5;
                ell.radiusX = 5.0;
                ell.radiusY = 5.0;
                rt.FillEllipse(&ell, b);
            }
            if let Some(ref b) = brush_text {
                let mut tr = d2d_rect(mic_rect);
                tr.left += 14.0;
                draw_text(&rt, "Dictate", &inner.fmt_icon, tr, b);
            }
        }
    }

    // 3. Privacy badge
    let priv_rect = inner.layout.zone_rect(PillZone::PrivacyToggle);
    let badge_color = privacy_badge_color(inner.view.privacy_mode, inner.view.sensitive_active);
    if let Ok(bg) = rt.CreateSolidColorBrush(&d2d_color(badge_color.with_alpha(0.20)), None) {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: d2d_rect(priv_rect),
                radiusX: 12.0,
                radiusY: 12.0,
            },
            &bg,
        );
    }
    if let Ok(fg) = rt.CreateSolidColorBrush(&d2d_color(badge_color), None) {
        rt.DrawRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: d2d_rect(priv_rect),
                radiusX: 12.0,
                radiusY: 12.0,
            },
            &fg,
            1.0,
            None,
        );
        let label = if inner.view.sensitive_active {
            "SAFE"
        } else {
            match inner.view.privacy_mode {
                PrivacyMode::LocalOnly => "LOCAL",
                PrivacyMode::HybridAuto => "HYBRID",
                PrivacyMode::CloudFast => "CLOUD",
            }
        };
        draw_text(&rt, label, &inner.fmt_badge, d2d_rect(priv_rect), &fg);
    }

    // 4. Keyboard toggle
    let kb_rect = inner.layout.zone_rect(PillZone::KeyboardToggle);
    let kb_bg = if inner.view.keyboard_visible {
        brush_active.as_ref()
    } else if inner.hover_zone == Some(PillZone::KeyboardToggle) {
        brush_hover.as_ref()
    } else {
        brush_surface.as_ref()
    };
    if let Some(b) = kb_bg {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: d2d_rect(kb_rect),
                radiusX: 10.0,
                radiusY: 10.0,
            },
            b,
        );
    }
    if let Some(ref b) = brush_text {
        draw_text(&rt, "KB", &inner.fmt_badge, d2d_rect(kb_rect), b);
    }

    // 5. Command toggle
    let cmd_rect = inner.layout.zone_rect(PillZone::CommandToggle);
    let cmd_bg = if inner.view.command_mode {
        brush_active.as_ref()
    } else if inner.hover_zone == Some(PillZone::CommandToggle) {
        brush_hover.as_ref()
    } else {
        brush_surface.as_ref()
    };
    if let Some(b) = cmd_bg {
        rt.FillRoundedRectangle(
            &D2D1_ROUNDED_RECT {
                rect: d2d_rect(cmd_rect),
                radiusX: 10.0,
                radiusY: 10.0,
            },
            b,
        );
    }
    if let Some(ref b) = brush_text {
        draw_text(&rt, ">_", &inner.fmt_badge, d2d_rect(cmd_rect), b);
    }

    // 6. Menu button
    let menu_rect = inner.layout.zone_rect(PillZone::MenuButton);
    if inner.hover_zone == Some(PillZone::MenuButton) {
        if let Some(ref b) = brush_hover {
            rt.FillRoundedRectangle(
                &D2D1_ROUNDED_RECT {
                    rect: d2d_rect(menu_rect),
                    radiusX: 10.0,
                    radiusY: 10.0,
                },
                b,
            );
        }
    }
    if let Some(ref b) = brush_muted {
        draw_text(&rt, "...", &inner.fmt_icon, d2d_rect(menu_rect), b);
    }

    if let Err(err) = rt.EndDraw(None, None) {
        if err.code() == D2DERR_RECREATE_TARGET {
            inner.render_target = None;
        }
    }
}
