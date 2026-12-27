use flowkey_core::privacy::ForegroundContext;
use windows::core::Interface;
use windows::Win32::System::Com::{
    CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED,
};
use windows::Win32::UI::Accessibility::{
    CUIAutomation, IUIAutomation, IUIAutomationTextPattern, IUIAutomationValuePattern,
    TextPatternRangeEndpoint_End, TextPatternRangeEndpoint_Start, TextUnit_Character,
    UIA_DocumentControlTypeId, UIA_EditControlTypeId, UIA_TextPatternId, UIA_ValuePatternId,
};

use super::window_info::query_foreground_window;

pub fn inspect_foreground_context() -> ForegroundContext {
    let (process_name, window_title) = query_foreground_window();
    let mut ctx = ForegroundContext {
        process_name,
        window_title,
        is_editable: true,
        ..Default::default()
    };

    if let Err(err) = populate_uia_fields(&mut ctx) {
        tracing::debug!("UIA inspection degraded cleanly: {err}");
    }
    ctx
}

fn populate_uia_fields(ctx: &mut ForegroundContext) -> Result<(), String> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);

        let automation: IUIAutomation =
            CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER)
                .map_err(|e| format!("CoCreateInstance(CUIAutomation): {e}"))?;

        let element = automation
            .GetFocusedElement()
            .map_err(|e| format!("GetFocusedElement: {e}"))?;

        if let Ok(is_pwd) = element.CurrentIsPassword() {
            ctx.is_password_field = is_pwd.as_bool();
        }
        if let Ok(name) = element.CurrentName() {
            ctx.control_name = name.to_string();
        }
        if let Ok(auto_id) = element.CurrentAutomationId() {
            ctx.automation_id = auto_id.to_string();
        }

        let mut focusable = true;
        if let Ok(f) = element.CurrentIsKeyboardFocusable() {
            focusable = f.as_bool();
        }

        let mut has_text_or_value = false;
        let mut is_edit_or_doc = false;
        if let Ok(ctrl_type) = element.CurrentControlType() {
            is_edit_or_doc =
                ctrl_type == UIA_EditControlTypeId || ctrl_type == UIA_DocumentControlTypeId;
        }

        // Check ValuePattern for empty-field & value
        if let Ok(unk) = element.GetCurrentPattern(UIA_ValuePatternId) {
            if let Ok(vp) = unk.cast::<IUIAutomationValuePattern>() {
                has_text_or_value = true;
                if let Ok(val) = vp.CurrentValue() {
                    let s = val.to_string();
                    ctx.field_is_empty = Some(s.is_empty());
                    if ctx.preceding_text.is_none() && !s.is_empty() {
                        let tail: String = s
                            .chars()
                            .rev()
                            .take(32)
                            .collect::<Vec<_>>()
                            .into_iter()
                            .rev()
                            .collect();
                        ctx.preceding_text = Some(tail);
                    }
                }
            }
        }

        // Check TextPattern for selection & preceding caret characters
        if let Ok(unk) = element.GetCurrentPattern(UIA_TextPatternId) {
            if let Ok(tp) = unk.cast::<IUIAutomationTextPattern>() {
                has_text_or_value = true;
                if let Ok(sel_arr) = tp.GetSelection() {
                    let count = sel_arr.Length().unwrap_or(0);
                    if count > 0 {
                        if let Ok(range) = sel_arr.GetElement(0) {
                            if let Ok(sel_bstr) = range.GetText(4096) {
                                let sel = sel_bstr.to_string();
                                if !sel.is_empty() {
                                    ctx.selected_text = Some(sel);
                                }
                            }
                            if let Ok(before) = range.Clone() {
                                if before
                                    .MoveEndpointByRange(
                                        TextPatternRangeEndpoint_End,
                                        &range,
                                        TextPatternRangeEndpoint_Start,
                                    )
                                    .is_ok()
                                {
                                    let _ = before.MoveEndpointByUnit(
                                        TextPatternRangeEndpoint_Start,
                                        TextUnit_Character,
                                        -32,
                                    );
                                    if let Ok(prev_bstr) = before.GetText(64) {
                                        let prev = prev_bstr.to_string();
                                        if !prev.is_empty() {
                                            ctx.preceding_text = Some(prev);
                                            ctx.field_is_empty = Some(false);
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                if ctx.field_is_empty.is_none() && ctx.preceding_text.is_none() {
                    if let Ok(doc) = tp.DocumentRange() {
                        if let Ok(doc_head) = doc.GetText(4) {
                            ctx.field_is_empty = Some(doc_head.to_string().is_empty());
                        }
                    }
                }
            }
        }

        ctx.is_editable = focusable && (is_edit_or_doc || has_text_or_value || focusable);
    }
    Ok(())
}
