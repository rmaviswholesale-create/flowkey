use std::cell::RefCell;
use std::rc::Rc;
use std::sync::mpsc::Sender;

use flowkey_core::config::{AppConfig, CloudSttProvider, DictionaryEntry, PrivacyMode};
use flowkey_engine::models::N5030_MODELS;
use flowkey_input::debouncer::DebouncerStats;
use windows::core::PCWSTR;
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{GetStockObject, HBRUSH, COLOR_BTNFACE, DEFAULT_GUI_FONT};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::{BST_CHECKED, BST_UNCHECKED};
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, GetWindowTextW,
    RegisterClassExW, SendMessageW, SetForegroundWindow, SetWindowLongPtrW, SetWindowPos,
    SetWindowTextW, ShowWindow, BM_GETCHECK, BM_SETCHECK, BS_AUTOCHECKBOX, BS_PUSHBUTTON,
    CBS_DROPDOWNLIST, CB_ADDSTRING, CB_GETCURSEL, CB_SETCURSEL, CREATESTRUCTW, ES_AUTOHSCROLL,
    ES_PASSWORD, ES_READONLY, GWLP_USERDATA, HMENU, HWND_TOP, SWP_NOMOVE, SWP_NOSIZE, SW_HIDE,
    SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_COMMAND, WM_CREATE, WM_DESTROY,
    WM_SETFONT, WNDCLASSEXW, WS_CAPTION, WS_CHILD, WS_EX_CLIENTEDGE, WS_OVERLAPPED, WS_SYSMENU,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};

use crate::platform::to_wide_null;

use super::{send_ui_event, UiEvent};

const ID_PRIVACY_COMBO: usize = 201;
const ID_PROVIDER_COMBO: usize = 202;
const ID_API_KEY_EDIT: usize = 203;
const ID_SAVE_KEY_BTN: usize = 204;
const ID_MODEL_COMBO: usize = 205;
const ID_DOWNLOAD_MODEL_BTN: usize = 206;
const ID_MODEL_STATUS_LBL: usize = 207;
const ID_DEB_ENABLED_CHK: usize = 208;
const ID_DEB_SPACE_EDIT: usize = 209;
const ID_DEB_BACK_EDIT: usize = 210;
const ID_DEB_STATS_LBL: usize = 211;
const ID_DICT_TERM_EDIT: usize = 212;
const ID_DICT_ALIAS_EDIT: usize = 213;
const ID_DICT_ADD_BTN: usize = 214;
const ID_DICT_COUNT_LBL: usize = 215;
const ID_HIST_PREVIEW_EDIT: usize = 216;
const ID_HIST_COPY_BTN: usize = 217;
const ID_HIST_CLEAR_BTN: usize = 218;
const ID_SAVE_BTN: usize = 219;
const ID_CLOSE_BTN: usize = 220;

struct SettingsControls {
    privacy_combo: HWND,
    provider_combo: HWND,
    api_key_edit: HWND,
    model_combo: HWND,
    model_status_lbl: HWND,
    deb_enabled_chk: HWND,
    deb_space_edit: HWND,
    deb_back_edit: HWND,
    deb_stats_lbl: HWND,
    dict_term_edit: HWND,
    dict_alias_edit: HWND,
    dict_count_lbl: HWND,
    hist_preview_edit: HWND,
}

struct SettingsInner {
    hwnd: HWND,
    wake_hwnd: HWND,
    tx: Sender<UiEvent>,
    config: AppConfig,
    latest_history: String,
    controls: Option<SettingsControls>,
}

pub struct SettingsWindow {
    hwnd: HWND,
    inner: Rc<RefCell<SettingsInner>>,
}

impl SettingsWindow {
    pub fn create(
        tx: Sender<UiEvent>,
        wake_hwnd: HWND,
        config: AppConfig,
    ) -> Result<Self, String> {
        let inner = Rc::new(RefCell::new(SettingsInner {
            hwnd: HWND::default(),
            wake_hwnd,
            tx,
            config,
            latest_history: String::new(),
            controls: None,
        }));

        let class_name = to_wide_null("FlowKeySettingsWindow");
        let title = to_wide_null("FlowKey Settings & API Keys");

        unsafe {
            let hinst = GetModuleHandleW(PCWSTR::null())
                .map_err(|e| format!("GetModuleHandleW: {e}"))?;
            let wc = WNDCLASSEXW {
                cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(settings_wnd_proc),
                hInstance: hinst.into(),
                hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as isize as *mut core::ffi::c_void),
                lpszClassName: PCWSTR(class_name.as_ptr()),
                ..Default::default()
            };
            RegisterClassExW(&wc);

            let raw_ptr = Rc::into_raw(Rc::clone(&inner)) as *const core::ffi::c_void;
            let hwnd = CreateWindowExW(
                Default::default(),
                PCWSTR(class_name.as_ptr()),
                PCWSTR(title.as_ptr()),
                WS_OVERLAPPED | WS_CAPTION | WS_SYSMENU,
                160,
                110,
                520,
                540,
                None,
                None,
                Some(hinst.into()),
                Some(raw_ptr),
            )
            .map_err(|e| format!("CreateWindowExW(Settings): {e}"))?;

            Ok(Self { hwnd, inner })
        }
    }

    pub fn open(
        &self,
        config: &AppConfig,
        deb_stats: &DebouncerStats,
        latest_history: &str,
        model_status: &str,
    ) {
        {
            let mut inner = self.inner.borrow_mut();
            inner.config = config.clone();
            inner.latest_history = latest_history.to_string();
            populate_controls(&inner, deb_stats, model_status);
        }
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOW);
            let _ = SetWindowPos(
                self.hwnd,
                Some(HWND_TOP),
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE,
            );
            let _ = SetForegroundWindow(self.hwnd);
        }
    }

    pub fn set_model_status(&self, status: &str) {
        let inner = self.inner.borrow();
        if let Some(ref c) = inner.controls {
            set_ctrl_text(c.model_status_lbl, status);
        }
    }

    pub fn update_debouncer_stats(&self, stats: &DebouncerStats) {
        let inner = self.inner.borrow();
        if let Some(ref c) = inner.controls {
            set_ctrl_text(c.deb_stats_lbl, &format_stats(stats));
        }
    }

    pub fn update_latest_history(&self, text: &str) {
        let mut inner = self.inner.borrow_mut();
        inner.latest_history = text.to_string();
        if let Some(ref c) = inner.controls {
            set_ctrl_text(c.hist_preview_edit, text);
        }
    }
}

impl Drop for SettingsWindow {
    fn drop(&mut self) {
        if !self.hwnd.0.is_null() {
            unsafe {
                let _ = DestroyWindow(self.hwnd);
            }
        }
    }
}

fn format_stats(stats: &DebouncerStats) -> String {
    format!(
        "Rescued today — Space chatter: {}, Backspace chatter: {}, Stuck repeats: {}",
        stats.blocked_space_chatter,
        stats.blocked_backspace_chatter,
        stats.blocked_stuck_repeats
    )
}

fn set_ctrl_text(hwnd: HWND, text: &str) {
    let wide = to_wide_null(text);
    unsafe {
        let _ = SetWindowTextW(hwnd, PCWSTR(wide.as_ptr()));
    }
}

fn get_ctrl_text(hwnd: HWND) -> String {
    let mut buf = [0u16; 1024];
    let len = unsafe { GetWindowTextW(hwnd, &mut buf) };
    if len > 0 {
        String::from_utf16_lossy(&buf[..len as usize])
    } else {
        String::new()
    }
}

#[allow(clippy::too_many_arguments)]
unsafe fn create_child(
    parent: HWND,
    hinst: HINSTANCE,
    class: &str,
    text: &str,
    ex_style: WINDOW_EX_STYLE,
    style: WINDOW_STYLE,
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    id: usize,
) -> HWND {
    let cls_w = to_wide_null(class);
    let txt_w = to_wide_null(text);
    let child = CreateWindowExW(
        ex_style,
        PCWSTR(cls_w.as_ptr()),
        PCWSTR(txt_w.as_ptr()),
        WINDOW_STYLE(WS_CHILD.0 | WS_VISIBLE.0 | style.0),
        x,
        y,
        w,
        h,
        Some(parent),
        Some(HMENU(id as *mut core::ffi::c_void)),
        Some(hinst),
        None,
    )
    .unwrap_or_default();

    let font = GetStockObject(DEFAULT_GUI_FONT);
    let _ = SendMessageW(
        child,
        WM_SETFONT,
        Some(WPARAM(font.0 as usize)),
        Some(LPARAM(1)),
    );
    child
}

fn combo_add(combo: HWND, label: &str) {
    let w = to_wide_null(label);
    unsafe {
        let _ = SendMessageW(
            combo,
            CB_ADDSTRING,
            Some(WPARAM(0)),
            Some(LPARAM(w.as_ptr() as isize)),
        );
    }
}

fn combo_set_sel(combo: HWND, idx: usize) {
    unsafe {
        let _ = SendMessageW(combo, CB_SETCURSEL, Some(WPARAM(idx)), Some(LPARAM(0)));
    }
}

fn combo_get_sel(combo: HWND) -> usize {
    let res = unsafe { SendMessageW(combo, CB_GETCURSEL, Some(WPARAM(0)), Some(LPARAM(0))) };
    if res.0 < 0 {
        0
    } else {
        res.0 as usize
    }
}

fn populate_controls(inner: &SettingsInner, deb_stats: &DebouncerStats, model_status: &str) {
    let Some(ref c) = inner.controls else {
        return;
    };

    let p_idx = match inner.config.privacy_mode {
        PrivacyMode::LocalOnly => 0,
        PrivacyMode::HybridAuto => 1,
        PrivacyMode::CloudFast => 2,
    };
    combo_set_sel(c.privacy_combo, p_idx);

    let prov_idx = match inner.config.cloud.provider {
        CloudSttProvider::Groq => 0,
        CloudSttProvider::OpenAi => 1,
        CloudSttProvider::Deepgram => 2,
        CloudSttProvider::CustomOpenAiCompat => 3,
    };
    combo_set_sel(c.provider_combo, prov_idx);
    set_ctrl_text(c.api_key_edit, "");

    let model_idx = N5030_MODELS
        .iter()
        .position(|m| m.filename == inner.config.local.active_model)
        .unwrap_or(0);
    combo_set_sel(c.model_combo, model_idx);
    set_ctrl_text(c.model_status_lbl, model_status);

    unsafe {
        let checked = if inner.config.input_rescue.enabled {
            BST_CHECKED.0 as usize
        } else {
            BST_UNCHECKED.0 as usize
        };
        let _ = SendMessageW(c.deb_enabled_chk, BM_SETCHECK, Some(WPARAM(checked)), Some(LPARAM(0)));
    }
    set_ctrl_text(
        c.deb_space_edit,
        &inner.config.input_rescue.space_chatter_ms.to_string(),
    );
    set_ctrl_text(
        c.deb_back_edit,
        &inner.config.input_rescue.backspace_chatter_ms.to_string(),
    );
    set_ctrl_text(c.deb_stats_lbl, &format_stats(deb_stats));

    set_ctrl_text(
        c.dict_count_lbl,
        &format!("Dictionary entries: {}", inner.config.dictation.dictionary.len()),
    );
    set_ctrl_text(c.hist_preview_edit, &inner.latest_history);
}

fn provider_from_idx(idx: usize) -> CloudSttProvider {
    match idx {
        0 => CloudSttProvider::Groq,
        1 => CloudSttProvider::OpenAi,
        2 => CloudSttProvider::Deepgram,
        _ => CloudSttProvider::CustomOpenAiCompat,
    }
}

fn privacy_from_idx(idx: usize) -> PrivacyMode {
    match idx {
        0 => PrivacyMode::LocalOnly,
        1 => PrivacyMode::HybridAuto,
        _ => PrivacyMode::CloudFast,
    }
}

unsafe extern "system" fn settings_wnd_proc(
    hwnd: HWND,
    msg: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    if msg == WM_CREATE {
        let cs = &*(lparam.0 as *const CREATESTRUCTW);
        if !cs.lpCreateParams.is_null() {
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, cs.lpCreateParams as isize);
            let inner_rc = Rc::from_raw(cs.lpCreateParams as *const RefCell<SettingsInner>);
            {
                let mut inner = inner_rc.borrow_mut();
                inner.hwnd = hwnd;
                let hinst: HINSTANCE = GetModuleHandleW(PCWSTR::null())
                    .map(|h| h.into())
                    .unwrap_or_default();

                // Row 1: Privacy Mode
                let _ = create_child(hwnd, hinst, "STATIC", "Privacy Mode:", Default::default(), Default::default(), 16, 18, 120, 20, 0);
                let privacy_combo = create_child(
                    hwnd,
                    hinst,
                    "COMBOBOX",
                    "",
                    Default::default(),
                    WINDOW_STYLE(CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0),
                    150,
                    14,
                    335,
                    120,
                    ID_PRIVACY_COMBO,
                );
                combo_add(privacy_combo, "Local Only (Air-Gapped 127.0.0.1)");
                combo_add(privacy_combo, "Hybrid Auto (Cloud when safe, Local on sensitive)");
                combo_add(privacy_combo, "Cloud Fast (Sensitive Guard still forces Local)");

                // Row 2: Cloud Provider & API Key
                let _ = create_child(hwnd, hinst, "STATIC", "Cloud Provider:", Default::default(), Default::default(), 16, 54, 120, 20, 0);
                let provider_combo = create_child(
                    hwnd,
                    hinst,
                    "COMBOBOX",
                    "",
                    Default::default(),
                    WINDOW_STYLE(CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0),
                    150,
                    50,
                    335,
                    120,
                    ID_PROVIDER_COMBO,
                );
                combo_add(provider_combo, "Groq (whisper-large-v3-turbo)");
                combo_add(provider_combo, "OpenAI (gpt-4o-mini-transcribe)");
                combo_add(provider_combo, "Deepgram (nova-3)");
                combo_add(provider_combo, "Custom OpenAI-Compatible");

                let _ = create_child(hwnd, hinst, "STATIC", "API Key (DPAPI):", Default::default(), Default::default(), 16, 88, 120, 20, 0);
                let api_key_edit = create_child(
                    hwnd,
                    hinst,
                    "EDIT",
                    "",
                    WS_EX_CLIENTEDGE,
                    WINDOW_STYLE(ES_PASSWORD as u32 | ES_AUTOHSCROLL as u32 | WS_TABSTOP.0),
                    150,
                    85,
                    245,
                    23,
                    ID_API_KEY_EDIT,
                );
                let _ = create_child(
                    hwnd,
                    hinst,
                    "BUTTON",
                    "Save Key",
                    Default::default(),
                    WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
                    405,
                    84,
                    80,
                    25,
                    ID_SAVE_KEY_BTN,
                );

                // Row 3: Local Model & Download
                let _ = create_child(hwnd, hinst, "STATIC", "Local Model:", Default::default(), Default::default(), 16, 126, 120, 20, 0);
                let model_combo = create_child(
                    hwnd,
                    hinst,
                    "COMBOBOX",
                    "",
                    Default::default(),
                    WINDOW_STYLE(CBS_DROPDOWNLIST as u32 | WS_TABSTOP.0 | WS_VSCROLL.0),
                    150,
                    122,
                    245,
                    120,
                    ID_MODEL_COMBO,
                );
                for entry in N5030_MODELS {
                    combo_add(model_combo, &format!("{} (~{} MB)", entry.filename, entry.approx_mb));
                }
                let _ = create_child(
                    hwnd,
                    hinst,
                    "BUTTON",
                    "Download",
                    Default::default(),
                    WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
                    405,
                    121,
                    80,
                    25,
                    ID_DOWNLOAD_MODEL_BTN,
                );
                let model_status_lbl = create_child(
                    hwnd,
                    hinst,
                    "STATIC",
                    "Model status: ready",
                    Default::default(),
                    Default::default(),
                    150,
                    152,
                    335,
                    18,
                    ID_MODEL_STATUS_LBL,
                );

                // Row 4: Stuck-Key Debouncer
                let deb_enabled_chk = create_child(
                    hwnd,
                    hinst,
                    "BUTTON",
                    "Enable Spacebar & Backspace Stuck-Key Rescue",
                    Default::default(),
                    WINDOW_STYLE(BS_AUTOCHECKBOX as u32 | WS_TABSTOP.0),
                    16,
                    184,
                    460,
                    22,
                    ID_DEB_ENABLED_CHK,
                );
                let _ = create_child(hwnd, hinst, "STATIC", "Space chatter (ms):", Default::default(), Default::default(), 16, 216, 130, 20, 0);
                let deb_space_edit = create_child(
                    hwnd,
                    hinst,
                    "EDIT",
                    "65",
                    WS_EX_CLIENTEDGE,
                    WINDOW_STYLE(ES_AUTOHSCROLL as u32 | WS_TABSTOP.0),
                    150,
                    213,
                    70,
                    23,
                    ID_DEB_SPACE_EDIT,
                );
                let _ = create_child(hwnd, hinst, "STATIC", "Backspace (ms):", Default::default(), Default::default(), 245, 216, 110, 20, 0);
                let deb_back_edit = create_child(
                    hwnd,
                    hinst,
                    "EDIT",
                    "75",
                    WS_EX_CLIENTEDGE,
                    WINDOW_STYLE(ES_AUTOHSCROLL as u32 | WS_TABSTOP.0),
                    365,
                    213,
                    70,
                    23,
                    ID_DEB_BACK_EDIT,
                );
                let deb_stats_lbl = create_child(
                    hwnd,
                    hinst,
                    "STATIC",
                    "Rescued today — Space: 0, Backspace: 0, Stuck: 0",
                    Default::default(),
                    Default::default(),
                    16,
                    244,
                    470,
                    20,
                    ID_DEB_STATS_LBL,
                );

                // Row 5: Personal Dictionary quick add
                let _ = create_child(hwnd, hinst, "STATIC", "Dictionary Term:", Default::default(), Default::default(), 16, 280, 120, 20, 0);
                let dict_term_edit = create_child(
                    hwnd,
                    hinst,
                    "EDIT",
                    "",
                    WS_EX_CLIENTEDGE,
                    WINDOW_STYLE(ES_AUTOHSCROLL as u32 | WS_TABSTOP.0),
                    150,
                    277,
                    120,
                    23,
                    ID_DICT_TERM_EDIT,
                );
                let dict_alias_edit = create_child(
                    hwnd,
                    hinst,
                    "EDIT",
                    "",
                    WS_EX_CLIENTEDGE,
                    WINDOW_STYLE(ES_AUTOHSCROLL as u32 | WS_TABSTOP.0),
                    280,
                    277,
                    115,
                    23,
                    ID_DICT_ALIAS_EDIT,
                );
                let _ = create_child(
                    hwnd,
                    hinst,
                    "BUTTON",
                    "Add Term",
                    Default::default(),
                    WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
                    405,
                    276,
                    80,
                    25,
                    ID_DICT_ADD_BTN,
                );
                let dict_count_lbl = create_child(
                    hwnd,
                    hinst,
                    "STATIC",
                    "Dictionary entries: 0 (aliases comma-separated)",
                    Default::default(),
                    Default::default(),
                    150,
                    306,
                    335,
                    18,
                    ID_DICT_COUNT_LBL,
                );

                // Row 6: History preview & actions
                let _ = create_child(hwnd, hinst, "STATIC", "Latest Dictation:", Default::default(), Default::default(), 16, 338, 120, 20, 0);
                let hist_preview_edit = create_child(
                    hwnd,
                    hinst,
                    "EDIT",
                    "",
                    WS_EX_CLIENTEDGE,
                    WINDOW_STYLE(ES_READONLY as u32 | ES_AUTOHSCROLL as u32),
                    150,
                    335,
                    335,
                    24,
                    ID_HIST_PREVIEW_EDIT,
                );
                let _ = create_child(
                    hwnd,
                    hinst,
                    "BUTTON",
                    "Re-copy Latest",
                    Default::default(),
                    WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
                    150,
                    368,
                    120,
                    26,
                    ID_HIST_COPY_BTN,
                );
                let _ = create_child(
                    hwnd,
                    hinst,
                    "BUTTON",
                    "Clear History",
                    Default::default(),
                    WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
                    280,
                    368,
                    115,
                    26,
                    ID_HIST_CLEAR_BTN,
                );

                // Bottom Save & Close
                let _ = create_child(
                    hwnd,
                    hinst,
                    "BUTTON",
                    "Save Settings",
                    Default::default(),
                    WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
                    290,
                    448,
                    105,
                    30,
                    ID_SAVE_BTN,
                );
                let _ = create_child(
                    hwnd,
                    hinst,
                    "BUTTON",
                    "Close",
                    Default::default(),
                    WINDOW_STYLE(BS_PUSHBUTTON as u32 | WS_TABSTOP.0),
                    405,
                    448,
                    80,
                    30,
                    ID_CLOSE_BTN,
                );

                inner.controls = Some(SettingsControls {
                    privacy_combo,
                    provider_combo,
                    api_key_edit,
                    model_combo,
                    model_status_lbl,
                    deb_enabled_chk,
                    deb_space_edit,
                    deb_back_edit,
                    deb_stats_lbl,
                    dict_term_edit,
                    dict_alias_edit,
                    dict_count_lbl,
                    hist_preview_edit,
                });
            }
            let _ = Rc::into_raw(inner_rc);
        }
        return LRESULT(0);
    }

    let ptr = GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const RefCell<SettingsInner>;
    if ptr.is_null() {
        return DefWindowProcW(hwnd, msg, wparam, lparam);
    }

    match msg {
        WM_CLOSE => {
            let _ = ShowWindow(hwnd, SW_HIDE);
            LRESULT(0)
        }
        WM_COMMAND => {
            let id = wparam.0 & 0xFFFF;
            let inner = &*ptr;
            if let Ok(mut guard) = inner.try_borrow_mut() {
                match id {
                    ID_SAVE_KEY_BTN => {
                        if let Some(ref c) = guard.controls {
                            let provider = provider_from_idx(combo_get_sel(c.provider_combo));
                            let key = get_ctrl_text(c.api_key_edit).trim().to_string();
                            if !key.is_empty() {
                                set_ctrl_text(c.api_key_edit, "");
                                send_ui_event(
                                    &guard.tx,
                                    guard.wake_hwnd,
                                    UiEvent::SaveApiKey { provider, key },
                                );
                            }
                        }
                    }
                    ID_DOWNLOAD_MODEL_BTN => {
                        if let Some(ref c) = guard.controls {
                            let idx = combo_get_sel(c.model_combo);
                            if let Some(entry) = N5030_MODELS.get(idx) {
                                set_ctrl_text(c.model_status_lbl, "Downloading model...");
                                send_ui_event(
                                    &guard.tx,
                                    guard.wake_hwnd,
                                    UiEvent::DownloadModel {
                                        model_id: entry.filename.to_string(),
                                    },
                                );
                            }
                        }
                    }
                    ID_DICT_ADD_BTN => {
                        let add_entry = guard.controls.as_ref().and_then(|c| {
                            let term = get_ctrl_text(c.dict_term_edit).trim().to_string();
                            if term.is_empty() {
                                return None;
                            }
                            let aliases_raw = get_ctrl_text(c.dict_alias_edit);
                            let aliases: Vec<String> = aliases_raw
                                .split(',')
                                .map(|s| s.trim().to_string())
                                .filter(|s| !s.is_empty())
                                .collect();
                            set_ctrl_text(c.dict_term_edit, "");
                            set_ctrl_text(c.dict_alias_edit, "");
                            Some(DictionaryEntry { term, aliases })
                        });
                        if let Some(entry) = add_entry {
                            guard.config.dictation.dictionary.push(entry);
                            let count = guard.config.dictation.dictionary.len();
                            if let Some(ref c) = guard.controls {
                                set_ctrl_text(
                                    c.dict_count_lbl,
                                    &format!("Dictionary entries: {count}"),
                                );
                            }
                        }
                    }
                    ID_HIST_COPY_BTN => {
                        let text = guard.latest_history.clone();
                        if !text.is_empty() {
                            send_ui_event(
                                &guard.tx,
                                guard.wake_hwnd,
                                UiEvent::CopyHistoryEntry(text),
                            );
                        }
                    }
                    ID_HIST_CLEAR_BTN => {
                        guard.latest_history.clear();
                        if let Some(ref c) = guard.controls {
                            set_ctrl_text(c.hist_preview_edit, "");
                        }
                        send_ui_event(&guard.tx, guard.wake_hwnd, UiEvent::ClearHistory);
                    }
                    ID_SAVE_BTN => {
                        let updated = guard.controls.as_ref().map(|c| {
                            let mut cfg = guard.config.clone();
                            cfg.privacy_mode = privacy_from_idx(combo_get_sel(c.privacy_combo));
                            cfg.cloud.provider = provider_from_idx(combo_get_sel(c.provider_combo));
                            let m_idx = combo_get_sel(c.model_combo);
                            if let Some(entry) = N5030_MODELS.get(m_idx) {
                                cfg.local.active_model = entry.filename.to_string();
                            }
                            let chk = SendMessageW(
                                c.deb_enabled_chk,
                                BM_GETCHECK,
                                Some(WPARAM(0)),
                                Some(LPARAM(0)),
                            );
                            cfg.input_rescue.enabled = chk.0 as u32 == BST_CHECKED.0;
                            if let Ok(ms) = get_ctrl_text(c.deb_space_edit).trim().parse::<u64>() {
                                cfg.input_rescue.space_chatter_ms = ms;
                            }
                            if let Ok(ms) = get_ctrl_text(c.deb_back_edit).trim().parse::<u64>() {
                                cfg.input_rescue.backspace_chatter_ms = ms;
                            }
                            cfg
                        });
                        if let Some(cfg) = updated {
                            guard.config = cfg.clone();
                            send_ui_event(
                                &guard.tx,
                                guard.wake_hwnd,
                                UiEvent::SettingsSaved(Box::new(cfg)),
                            );
                        }
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    ID_CLOSE_BTN => {
                        let _ = ShowWindow(hwnd, SW_HIDE);
                    }
                    _ => {}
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
