pub mod keyboard;
pub mod pill;
pub mod settings;
pub mod tray;

use std::sync::mpsc::Sender;

use flowkey_core::config::{AppConfig, CloudSttProvider, KeyboardViewMode, PrivacyMode};
use flowkey_input::keyboard::KeyAction;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HWND, LPARAM, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::{D2D1_COLOR_F, D2D_RECT_F};
use windows::Win32::Graphics::Direct2D::{
    D2D1CreateFactory, ID2D1Factory, ID2D1HwndRenderTarget, ID2D1SolidColorBrush,
    D2D1_DRAW_TEXT_OPTIONS_CLIP, D2D1_FACTORY_TYPE_SINGLE_THREADED,
    D2D1_HWND_RENDER_TARGET_PROPERTIES, D2D1_RENDER_TARGET_PROPERTIES,
};
use windows::Win32::Graphics::DirectWrite::{
    DWriteCreateFactory, IDWriteFactory, IDWriteTextFormat, DWRITE_FACTORY_TYPE_SHARED,
    DWRITE_FONT_STYLE_NORMAL, DWRITE_FONT_WEIGHT, DWRITE_MEASURING_MODE_NATURAL,
    DWRITE_PARAGRAPH_ALIGNMENT_CENTER, DWRITE_TEXT_ALIGNMENT,
};
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_APP};

use crate::platform::to_wide_null;
use crate::theme::{RectDip, Rgba};

pub const WM_FLOWKEY_WAKE: u32 = WM_APP + 100;

#[derive(Debug)]
pub enum UiEvent {
    StartDictation,
    StopDictation,
    ToggleDictation,
    CyclePrivacyMode,
    SetPrivacyMode(PrivacyMode),
    ToggleKeyboard,
    SetKeyboardMode(KeyboardViewMode),
    ToggleCommandMode,
    OpenQuickMenu { screen_x: i32, screen_y: i32 },
    ToggleDebouncer,
    UndoLastDictation,
    OpenSettings,
    OpenConfigFolder,
    PillMoved { x: i32, y: i32 },
    KeyboardMoved { x: i32, y: i32 },
    KeyboardKeyAction(KeyAction),
    SettingsSaved(Box<AppConfig>),
    SaveApiKey { provider: CloudSttProvider, key: String },
    DownloadModel { model_id: String },
    ClearHistory,
    CopyHistoryEntry(String),
    ExitApp,
}

pub(crate) fn send_ui_event(tx: &Sender<UiEvent>, wake_hwnd: HWND, event: UiEvent) {
    let _ = tx.send(event);
    if !wake_hwnd.0.is_null() {
        unsafe {
            let _ = PostMessageW(Some(wake_hwnd), WM_FLOWKEY_WAKE, WPARAM(0), LPARAM(0));
        }
    }
}

pub(crate) fn d2d_color(c: Rgba) -> D2D1_COLOR_F {
    D2D1_COLOR_F {
        r: c.r,
        g: c.g,
        b: c.b,
        a: c.a,
    }
}

pub(crate) fn d2d_rect(r: RectDip) -> D2D_RECT_F {
    D2D_RECT_F {
        left: r.x,
        top: r.y,
        right: r.x + r.w,
        bottom: r.y + r.h,
    }
}

pub(crate) fn create_d2d_factory() -> Result<ID2D1Factory, String> {
    unsafe {
        D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)
            .map_err(|e| format!("D2D1CreateFactory failed: {e}"))
    }
}

pub(crate) fn create_dwrite_factory() -> Result<IDWriteFactory, String> {
    unsafe {
        DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)
            .map_err(|e| format!("DWriteCreateFactory failed: {e}"))
    }
}

pub(crate) fn create_text_format(
    dwrite: &IDWriteFactory,
    font_size: f32,
    weight: DWRITE_FONT_WEIGHT,
    align: DWRITE_TEXT_ALIGNMENT,
) -> Result<IDWriteTextFormat, String> {
    let family = to_wide_null("Segoe UI");
    let locale = to_wide_null("en-US");
    unsafe {
        let fmt = dwrite
            .CreateTextFormat(
                PCWSTR(family.as_ptr()),
                None,
                weight,
                DWRITE_FONT_STYLE_NORMAL,
                windows::Win32::Graphics::DirectWrite::DWRITE_FONT_STRETCH_NORMAL,
                font_size,
                PCWSTR(locale.as_ptr()),
            )
            .map_err(|e| format!("CreateTextFormat failed: {e}"))?;
        let _ = fmt.SetTextAlignment(align);
        let _ = fmt.SetParagraphAlignment(DWRITE_PARAGRAPH_ALIGNMENT_CENTER);
        Ok(fmt)
    }
}

pub(crate) fn draw_text(
    rt: &ID2D1HwndRenderTarget,
    text: &str,
    fmt: &IDWriteTextFormat,
    rect: D2D_RECT_F,
    brush: &ID2D1SolidColorBrush,
) {
    let utf16: Vec<u16> = text.encode_utf16().collect();
    if utf16.is_empty() {
        return;
    }
    unsafe {
        rt.DrawText(
            &utf16,
            fmt,
            &rect,
            brush,
            D2D1_DRAW_TEXT_OPTIONS_CLIP,
            DWRITE_MEASURING_MODE_NATURAL,
        );
    }
}

pub(crate) fn window_dpi(hwnd: HWND) -> u32 {
    let dpi = unsafe { GetDpiForWindow(hwnd) };
    if dpi == 0 {
        96
    } else {
        dpi
    }
}

pub(crate) fn make_hwnd_render_target(
    factory: &ID2D1Factory,
    hwnd: HWND,
    width_px: u32,
    height_px: u32,
) -> Result<ID2D1HwndRenderTarget, String> {
    let rt_props = D2D1_RENDER_TARGET_PROPERTIES {
        dpiX: 96.0,
        dpiY: 96.0,
        ..Default::default()
    };
    let hwnd_props = D2D1_HWND_RENDER_TARGET_PROPERTIES {
        hwnd,
        pixelSize: windows::Win32::Graphics::Direct2D::Common::D2D_SIZE_U {
            width: width_px.max(1),
            height: height_px.max(1),
        },
        presentOptions: Default::default(),
    };
    unsafe {
        let rt = factory
            .CreateHwndRenderTarget(&rt_props, &hwnd_props)
            .map_err(|e| format!("CreateHwndRenderTarget failed: {e}"))?;
        let dpi = window_dpi(hwnd) as f32;
        rt.SetDpi(dpi, dpi);
        Ok(rt)
    }
}
