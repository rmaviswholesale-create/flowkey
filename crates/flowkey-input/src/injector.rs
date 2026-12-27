use flowkey_core::privacy::{AppCategory, ForegroundContext};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InjectionMethod {
    DirectUnicode,
    ClipboardCtrlV,
    ClipboardShiftInsert,
    ClipboardCtrlShiftV,
    ClipboardOnlyFallback { reason: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InjectionPlan {
    pub final_text: String,
    pub method: InjectionMethod,
    pub char_len_utf16: usize,
    pub restore_clipboard: bool,
}

pub fn plan_injection(
    text: &str,
    ctx: &ForegroundContext,
    category: AppCategory,
) -> InjectionPlan {
    if !ctx.is_editable {
        let final_text = text.to_string();
        let char_len_utf16 = final_text.encode_utf16().count();
        return InjectionPlan {
            final_text,
            method: InjectionMethod::ClipboardOnlyFallback {
                reason: "No editable text field focused — copied to clipboard".into(),
            },
            char_len_utf16,
            restore_clipboard: false,
        };
    }

    let mut working = if category == AppCategory::Terminal {
        let trimmed = text.trim_end_matches(['\r', '\n']);
        collapse_newlines_to_spaces(trimmed)
    } else {
        text.to_string()
    };

    if category != AppCategory::Terminal && category != AppCategory::Ide {
        let cap_needed = ctx.field_is_empty == Some(true)
            || ctx
                .preceding_text
                .as_deref()
                .is_some_and(ends_sentence_or_newline);
        if cap_needed {
            working = capitalize_first_ascii_alpha(&working);
        }
    }

    if ctx.field_is_empty != Some(true) && !working.is_empty() {
        if let Some(prev) = ctx.preceding_text.as_deref() {
            if needs_leading_space(prev, &working) {
                working.insert(0, ' ');
            }
        }
    }

    let char_len_utf16 = working.encode_utf16().count();
    let (method, restore_clipboard) = select_method(&working, char_len_utf16, ctx, category);

    InjectionPlan {
        final_text: working,
        method,
        char_len_utf16,
        restore_clipboard,
    }
}

fn collapse_newlines_to_spaces(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let mut in_newline_run = false;
    for ch in input.chars() {
        if ch == '\r' || ch == '\n' {
            if !in_newline_run {
                out.push(' ');
                in_newline_run = true;
            }
        } else {
            in_newline_run = false;
            out.push(ch);
        }
    }
    out
}

fn ends_sentence_or_newline(prev: &str) -> bool {
    if prev.ends_with('\n') || prev.ends_with('\r') {
        return true;
    }
    let trimmed = prev.trim_end_matches(' ');
    trimmed.ends_with(['.', '!', '?'])
}

fn capitalize_first_ascii_alpha(input: &str) -> String {
    let Some((idx, ch)) = input.char_indices().find(|(_, c)| c.is_ascii_alphabetic()) else {
        return input.to_string();
    };
    let mut out = String::with_capacity(input.len());
    out.push_str(&input[..idx]);
    out.push(ch.to_ascii_uppercase());
    out.push_str(&input[idx + ch.len_utf8()..]);
    out
}

fn needs_leading_space(prev: &str, next: &str) -> bool {
    let Some(last_prev) = prev.chars().next_back() else {
        return false;
    };
    if last_prev.is_whitespace() || matches!(last_prev, '(' | '[' | '{' | '"' | '\'' | '/' | '\\')
    {
        return false;
    }

    let Some(first_next) = next.chars().next() else {
        return false;
    };
    !(first_next.is_whitespace()
        || matches!(
            first_next,
            '.' | ',' | '!' | '?' | ';' | ':' | ')' | ']' | '}' | '\''
        ))
}

fn select_method(
    final_text: &str,
    char_len_utf16: usize,
    ctx: &ForegroundContext,
    category: AppCategory,
) -> (InjectionMethod, bool) {
    if category == AppCategory::Terminal {
        let exe = ctx
            .process_name
            .rsplit(['\\', '/'])
            .next()
            .unwrap_or(&ctx.process_name)
            .to_ascii_lowercase();

        match exe.as_str() {
            "wt.exe"
            | "wt"
            | "windowsterminal.exe"
            | "windowsterminal"
            | "alacritty.exe"
            | "alacritty"
            | "wezterm-gui.exe"
            | "wezterm-gui" => (InjectionMethod::ClipboardCtrlShiftV, true),
            "mintty.exe" | "mintty" | "conemu64.exe" | "conemu64" | "conemu.exe" => {
                (InjectionMethod::ClipboardShiftInsert, true)
            }
            "cmd.exe" | "cmd" | "powershell.exe" | "powershell" | "pwsh.exe" | "pwsh"
            | "bash.exe" | "bash" => {
                if char_len_utf16 <= 32 {
                    (InjectionMethod::DirectUnicode, false)
                } else {
                    (InjectionMethod::ClipboardShiftInsert, true)
                }
            }
            _ => {
                if char_len_utf16 <= 32 {
                    (InjectionMethod::DirectUnicode, false)
                } else {
                    (InjectionMethod::ClipboardCtrlShiftV, true)
                }
            }
        }
    } else if char_len_utf16 <= 40 && !final_text.contains(['\n', '\r']) {
        (InjectionMethod::DirectUnicode, false)
    } else {
        (InjectionMethod::ClipboardCtrlV, true)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx_editable(proc_name: &str) -> ForegroundContext {
        ForegroundContext {
            process_name: proc_name.to_string(),
            is_editable: true,
            ..ForegroundContext::default()
        }
    }

    #[test]
    fn non_editable_focus_returns_clipboard_only_fallback() {
        let ctx = ForegroundContext {
            process_name: "chrome.exe".into(),
            is_editable: false,
            ..ForegroundContext::default()
        };
        let plan = plan_injection("hello world", &ctx, AppCategory::Browser);
        assert_eq!(plan.final_text, "hello world");
        assert_eq!(plan.char_len_utf16, 11);
        assert!(!plan.restore_clipboard);
        assert_eq!(
            plan.method,
            InjectionMethod::ClipboardOnlyFallback {
                reason: "No editable text field focused — copied to clipboard".into(),
            }
        );
    }

    #[test]
    fn empty_field_capitalizes_and_adds_no_leading_space() {
        let mut ctx = ctx_editable("notepad.exe");
        ctx.field_is_empty = Some(true);
        ctx.preceding_text = Some("ignored".into());

        let plan = plan_injection("hello world", &ctx, AppCategory::Document);
        assert_eq!(plan.final_text, "Hello world");
        assert_eq!(plan.method, InjectionMethod::DirectUnicode);
        assert!(!plan.restore_clipboard);
    }

    #[test]
    fn sentence_end_in_preceding_text_capitalizes() {
        for prev in ["Done. ", "Wow! ", "Really? ", "Line one\n"] {
            let mut ctx = ctx_editable("WINWORD.EXE");
            ctx.field_is_empty = Some(false);
            ctx.preceding_text = Some(prev.into());

            let plan = plan_injection("next sentence", &ctx, AppCategory::Document);
            assert_eq!(plan.final_text, "Next sentence", "failed for prev={prev:?}");
        }
    }

    #[test]
    fn smart_leading_space_inserted_mid_sentence_and_skipped_for_delimiters() {
        let mut ctx = ctx_editable("slack.exe");
        ctx.field_is_empty = Some(false);
        ctx.preceding_text = Some("hello".into());
        assert_eq!(
            plan_injection("world", &ctx, AppCategory::Chat).final_text,
            " world"
        );

        // Punctuation next -> no leading space
        assert_eq!(
            plan_injection(", world", &ctx, AppCategory::Chat).final_text,
            ", world"
        );
        assert_eq!(
            plan_injection("!", &ctx, AppCategory::Chat).final_text,
            "!"
        );

        // Opening delimiter or slash before -> no leading space
        for prev in ["(", "[", "{", "\"", "'", "/", "\\", "hello "] {
            ctx.preceding_text = Some(prev.into());
            assert_eq!(
                plan_injection("item", &ctx, AppCategory::Chat).final_text,
                "item",
                "unexpected space after prev={prev:?}"
            );
        }
    }

    #[test]
    fn ide_preserves_casing_without_auto_capitalization() {
        let mut ctx = ctx_editable("Code.exe");
        ctx.field_is_empty = Some(true);
        let plan = plan_injection("camelCaseVar", &ctx, AppCategory::Ide);
        assert_eq!(plan.final_text, "camelCaseVar");

        ctx.field_is_empty = Some(false);
        ctx.preceding_text = Some("let x = ".into());
        let plan2 = plan_injection("foo_bar", &ctx, AppCategory::Ide);
        assert_eq!(plan2.final_text, "foo_bar");
    }

    #[test]
    fn terminal_strips_trailing_newlines_collapses_internal_and_never_capitalizes() {
        let mut ctx = ctx_editable("wt.exe");
        ctx.field_is_empty = Some(true);
        let plan = plan_injection("git status\r\ngit diff\r\n", &ctx, AppCategory::Terminal);
        assert_eq!(plan.final_text, "git status git diff");
        assert_eq!(plan.method, InjectionMethod::ClipboardCtrlShiftV);
        assert!(plan.restore_clipboard);
    }

    #[test]
    fn terminal_method_selection_by_process() {
        for proc in ["wt.exe", "windowsterminal.exe", "alacritty.exe", "wezterm-gui.exe"] {
            let ctx = ctx_editable(proc);
            let plan = plan_injection("ls", &ctx, AppCategory::Terminal);
            assert_eq!(plan.method, InjectionMethod::ClipboardCtrlShiftV);
            assert!(plan.restore_clipboard);
        }

        for proc in ["mintty.exe", "conemu64.exe"] {
            let ctx = ctx_editable(proc);
            let plan = plan_injection("ls", &ctx, AppCategory::Terminal);
            assert_eq!(plan.method, InjectionMethod::ClipboardShiftInsert);
            assert!(plan.restore_clipboard);
        }

        for proc in ["cmd.exe", "powershell.exe", "pwsh.exe", "bash.exe"] {
            let ctx = ctx_editable(proc);
            let short = plan_injection("echo hi", &ctx, AppCategory::Terminal);
            assert_eq!(short.method, InjectionMethod::DirectUnicode);
            assert!(!short.restore_clipboard);

            let long_str = "a".repeat(33);
            let long = plan_injection(&long_str, &ctx, AppCategory::Terminal);
            assert_eq!(long.method, InjectionMethod::ClipboardShiftInsert);
            assert!(long.restore_clipboard);
        }
    }

    #[test]
    fn non_terminal_switches_to_clipboard_ctrl_v_when_long_or_multiline() {
        let ctx = ctx_editable("notepad.exe");
        let short = plan_injection("1234567890123456789012345678901234567890", &ctx, AppCategory::Document);
        assert_eq!(short.char_len_utf16, 40);
        assert_eq!(short.method, InjectionMethod::DirectUnicode);
        assert!(!short.restore_clipboard);

        let long = plan_injection("12345678901234567890123456789012345678901", &ctx, AppCategory::Document);
        assert_eq!(long.char_len_utf16, 41);
        assert_eq!(long.method, InjectionMethod::ClipboardCtrlV);
        assert!(long.restore_clipboard);

        let multiline = plan_injection("line1\nline2", &ctx, AppCategory::Document);
        assert_eq!(multiline.method, InjectionMethod::ClipboardCtrlV);
        assert!(multiline.restore_clipboard);
    }

    #[test]
    fn utf16_length_counts_surrogate_pairs_accurately() {
        let ctx = ctx_editable("notepad.exe");
        // 21 emojis = 42 UTF-16 code units (> 40), so ClipboardCtrlV must be selected
        let emojis = "🚀".repeat(21);
        let plan = plan_injection(&emojis, &ctx, AppCategory::Document);
        assert_eq!(plan.char_len_utf16, 42);
        assert_eq!(plan.method, InjectionMethod::ClipboardCtrlV);
    }

    #[test]
    fn email_and_browser_capitalize_only_on_empty_or_sentence_boundary() {
        let mut ctx = ctx_editable("outlook.exe");
        ctx.field_is_empty = Some(false);
        ctx.preceding_text = Some("Hi team, ".into());
        let after_comma = plan_injection("thanks for the update", &ctx, AppCategory::Email);
        assert_eq!(after_comma.final_text, "thanks for the update");

        ctx.preceding_text = Some("Hi team.".into());
        let after_dot_no_space = plan_injection("please review", &ctx, AppCategory::Browser);
        assert_eq!(after_dot_no_space.final_text, " Please review");
    }

    #[test]
    fn terminal_full_path_and_unknown_terminal_fallback() {
        let ctx_wez = ctx_editable(r"C:\Program Files\WezTerm\wezterm-gui.exe");
        let plan_wez = plan_injection("cargo test\n", &ctx_wez, AppCategory::Terminal);
        assert_eq!(plan_wez.final_text, "cargo test");
        assert_eq!(plan_wez.method, InjectionMethod::ClipboardCtrlShiftV);
        assert!(plan_wez.restore_clipboard);

        let ctx_other = ctx_editable("tabby.exe");
        let short = plan_injection("ls -la", &ctx_other, AppCategory::Terminal);
        assert_eq!(short.method, InjectionMethod::DirectUnicode);
        assert!(!short.restore_clipboard);

        let long_text = "x".repeat(33);
        let long = plan_injection(&long_text, &ctx_other, AppCategory::Terminal);
        assert_eq!(long.method, InjectionMethod::ClipboardCtrlShiftV);
        assert!(long.restore_clipboard);
    }

    #[test]
    fn empty_and_none_context_edge_cases() {
        let ctx = ctx_editable("notepad.exe");
        let empty = plan_injection("", &ctx, AppCategory::Document);
        assert_eq!(empty.final_text, "");
        assert_eq!(empty.char_len_utf16, 0);
        assert_eq!(empty.method, InjectionMethod::DirectUnicode);

        let term_ctx = ctx_editable("pwsh.exe");
        let term_only_nl = plan_injection("\r\n\n", &term_ctx, AppCategory::Terminal);
        assert_eq!(term_only_nl.final_text, "");
        assert_eq!(term_only_nl.method, InjectionMethod::DirectUnicode);
    }
}
