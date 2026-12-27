use std::sync::OnceLock;

use regex::{NoExpand, Regex};

use crate::config::{AppStyleRule, DictionaryEntry, DictationConfig, FillerLevel};
use crate::privacy::{AppCategory, ForegroundContext, SensitivityVerdict};

#[derive(Debug, Clone)]
pub struct PostProcessInput<'a> {
    pub raw_text: &'a str,
    pub context: &'a ForegroundContext,
    pub verdict: &'a SensitivityVerdict,
    pub command_mode: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SelectionTransform {
    Uppercase,
    Lowercase,
    TitleCase,
    BulletList,
    NumberedList,
    WrapQuotes,
    WrapBackticks,
    TrimWhitespace,
    DeleteSelection,
    CloudRewrite { instruction: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceCommand {
    DeleteLastDictation,
    Undo,
    SelectAll,
    Copy,
    Paste,
    NewLine,
    TransformSelection(SelectionTransform),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PostProcessOutput {
    InsertText(String),
    ExecuteCommand(VoiceCommand),
    Empty,
}

pub fn build_whisper_prompt(dict: &[DictionaryEntry], max_chars: usize) -> String {
    if max_chars == 0 || dict.is_empty() {
        return String::new();
    }
    let mut out = String::new();
    for entry in dict {
        let term = entry.term.trim();
        if term.is_empty() {
            continue;
        }
        if out.is_empty() {
            if term.len() <= max_chars {
                out.push_str(term);
            }
        } else if out.len() + 2 + term.len() <= max_chars {
            out.push_str(", ");
            out.push_str(term);
        } else {
            break;
        }
    }
    out
}

pub fn process_transcript(input: &PostProcessInput, cfg: &DictationConfig) -> PostProcessOutput {
    // Stage 1: Whisper hallucination filter
    let Some(cleaned) = filter_hallucinations(input.raw_text) else {
        return PostProcessOutput::Empty;
    };

    // Stage 2: Voice command detection
    if let Some(cmd_out) = detect_voice_command(&cleaned, input.command_mode, cfg) {
        return cmd_out;
    }

    let mut text = cleaned;

    // Stage 3: Spoken self-correction / backtrack
    if cfg.enable_self_correction {
        text = apply_self_correction(&text);
        if text.trim().is_empty() {
            return PostProcessOutput::Empty;
        }
    }

    let matching_rule = find_matching_app_style(&input.context.process_name, &cfg.app_styles);
    let disable_fillers = matching_rule.is_some_and(|r| r.disable_fillers);

    // Stage 4: Filler word removal
    if !disable_fillers && cfg.filler_level != FillerLevel::Off {
        text = remove_fillers(&text, cfg.filler_level, input.verdict.category);
        if text.trim().is_empty() {
            return PostProcessOutput::Empty;
        }
    }

    // Stage 5: Spoken formatting & smart lists
    if cfg.enable_spoken_formatting {
        text = apply_spoken_formatting(&text);
    }
    if cfg.enable_smart_lists {
        text = apply_smart_lists(&text);
    }
    if text.trim().is_empty() {
        return PostProcessOutput::Empty;
    }

    // Stage 6: Personal dictionary exact/alias replacement
    if !cfg.dictionary.is_empty() {
        text = apply_dictionary(&text, &cfg.dictionary);
    }

    // Stage 7: Voice snippets trigger expansion
    if !cfg.snippets.is_empty() {
        text = apply_snippets(&text, &cfg.snippets);
    }

    // Stage 8: App-category style polish + AppStyleRule overrides
    text = apply_app_style(
        &text,
        input.verdict.category,
        matching_rule,
        &cfg.dictionary,
    );

    let trimmed = text.trim_matches([' ', '\t']);
    if trimmed.is_empty() {
        PostProcessOutput::Empty
    } else {
        PostProcessOutput::InsertText(trimmed.to_string())
    }
}

// ---------- Stage 1: Hallucination Filter ----------

fn artifact_tag_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:\[(?:blank_audio|silence|music|applause|laughter|coughing|cheering|sighs?|inaudible)\]|\((?:blank audio|silence|music|upbeat music|soft music|applause|laughter|coughing|cheering|sighs?|inaudible)\)|♪[^♪]*♪)",
        )
        .expect("valid artifact tag regex")
    })
}

fn multi_space_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"[ \t]{2,}").expect("valid multi-space regex"))
}

fn filter_hallucinations(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }

    let stripped = artifact_tag_regex().replace_all(trimmed, " ");
    let normalized = multi_space_regex().replace_all(stripped.trim(), " ");
    let candidate = normalized.trim();
    if candidate.is_empty() {
        return None;
    }

    let bare = candidate
        .trim_end_matches(['.', '!', '?', ' '])
        .to_ascii_lowercase();
    const LONE_HALLUCINATIONS: &[&str] = &[
        "thank you for watching",
        "thanks for watching",
        "subscribe to my channel",
        "please subscribe",
        "subtitles by",
        "amara.org",
    ];
    if LONE_HALLUCINATIONS.contains(&bare.as_str()) {
        return None;
    }

    Some(candidate.to_string())
}

// ---------- Stage 2: Voice Command Detection ----------

fn strip_wake_prefix<'a>(text: &'a str, wake_prefix: &str) -> Option<&'a str> {
    let trimmed = text.trim();
    let lower = trimmed.to_ascii_lowercase();

    let mut prefixes: Vec<String> = Vec::with_capacity(2);
    let custom = wake_prefix.trim().to_ascii_lowercase();
    if !custom.is_empty() {
        prefixes.push(custom);
    }
    prefixes.push("hey flow".to_string());

    for prefix in prefixes {
        if lower.starts_with(&prefix) {
            let rest = &trimmed[prefix.len()..];
            if rest.is_empty()
                || rest.starts_with(|c: char| c.is_whitespace() || matches!(c, ',' | ':' | '-'))
            {
                let body = rest.trim_start_matches(|c: char| {
                    c.is_whitespace() || matches!(c, ',' | ':' | '-')
                });
                return Some(body);
            }
        }
    }
    None
}

fn detect_voice_command(
    text: &str,
    command_mode: bool,
    cfg: &DictationConfig,
) -> Option<PostProcessOutput> {
    let body = if command_mode {
        strip_wake_prefix(text, &cfg.command_wake_prefix).unwrap_or(text.trim())
    } else {
        strip_wake_prefix(text, &cfg.command_wake_prefix)?
    };

    let clean_body = body.trim().trim_end_matches(['.', '!', '?']).trim();
    if clean_body.is_empty() {
        return Some(PostProcessOutput::Empty);
    }

    let norm = multi_space_regex()
        .replace_all(&clean_body.to_ascii_lowercase(), " ")
        .to_string();

    let cmd = match norm.as_str() {
        "delete last dictation" | "delete that" | "undo last dictation" => {
            VoiceCommand::DeleteLastDictation
        }
        "undo" | "undo that" => VoiceCommand::Undo,
        "select all" => VoiceCommand::SelectAll,
        "copy" | "copy that" | "copy selection" => VoiceCommand::Copy,
        "paste" | "paste that" => VoiceCommand::Paste,
        "new line" | "newline" => VoiceCommand::NewLine,
        "uppercase" | "upper case" | "all caps" | "make uppercase" | "make it uppercase" => {
            VoiceCommand::TransformSelection(SelectionTransform::Uppercase)
        }
        "lowercase" | "lower case" | "make lowercase" | "make it lowercase" => {
            VoiceCommand::TransformSelection(SelectionTransform::Lowercase)
        }
        "title case" | "make title case" | "capitalize" => {
            VoiceCommand::TransformSelection(SelectionTransform::TitleCase)
        }
        "bullet list"
        | "bullets"
        | "make bullet list"
        | "turn into bullet list"
        | "make it a bullet list" => {
            VoiceCommand::TransformSelection(SelectionTransform::BulletList)
        }
        "numbered list"
        | "make numbered list"
        | "turn into numbered list"
        | "make it a numbered list" => {
            VoiceCommand::TransformSelection(SelectionTransform::NumberedList)
        }
        "wrap quotes" | "wrap in quotes" | "put in quotes" | "quote this" => {
            VoiceCommand::TransformSelection(SelectionTransform::WrapQuotes)
        }
        "wrap backticks" | "wrap in backticks" | "put in backticks" | "code block" => {
            VoiceCommand::TransformSelection(SelectionTransform::WrapBackticks)
        }
        "trim whitespace" | "trim" | "clean whitespace" => {
            VoiceCommand::TransformSelection(SelectionTransform::TrimWhitespace)
        }
        "delete selection" | "delete selected" => {
            VoiceCommand::TransformSelection(SelectionTransform::DeleteSelection)
        }
        _ => VoiceCommand::TransformSelection(SelectionTransform::CloudRewrite {
            instruction: clean_body.to_string(),
        }),
    };

    Some(PostProcessOutput::ExecuteCommand(cmd))
}

// ---------- Stage 3: Spoken Self-Correction / Backtrack ----------

fn explicit_backtrack_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?is)^.*\b(?:scratch\s+that|actually,?\s+wait|no,?\s+wait|never\s*mind)\b[.,:\s—–-]*")
            .expect("valid backtrack regex")
    })
}

fn i_mean_backtrack_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?is)^.+?(?:,\s*i\s+mean\b|\s+[—–-]\s*i\s+mean\b|\s+i\s+mean\s*,)[,:\s—–-]*")
            .expect("valid i-mean backtrack regex")
    })
}

fn what_i_mean_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"(?i)\bwhat\s+i\s+mean\b").expect("valid what-i-mean regex"))
}

fn apply_self_correction(text: &str) -> String {
    let mut cur = text.to_string();
    loop {
        let next = explicit_backtrack_regex().replace(&cur, "").to_string();
        if next.len() != cur.len() {
            cur = next;
            continue;
        }
        if !what_i_mean_regex().is_match(&cur) {
            if let Some(m) = i_mean_backtrack_regex().find(&cur) {
                cur = cur[m.end()..].to_string();
                continue;
            }
        }
        break;
    }
    cur.trim().to_string()
}

// ---------- Stage 4: Filler Word Removal ----------

fn light_filler_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:,\s*)?\b(?:u+m+|u+h+|e+r+|a+h+)\b(?:\s*,)?")
            .expect("valid light filler regex")
    })
}

fn standard_hesitation_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:,\s*)?\b(?:u+m+|u+h+|e+r+|a+h+|h+m+|erm+)\b(?:\s*,)?")
            .expect("valid standard hesitation regex")
    })
}

fn standard_leading_filler_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?im)(^|[.!?]\s+)\b(?:like|well),\s+")
            .expect("valid standard leading filler regex")
    })
}

fn aggressive_filler_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)(?:,\s*)?\b(?:you\s+know|basically|literally|sort\s+of|kind\s+of|i\s+mean)\b(?:\s*,)?",
        )
        .expect("valid aggressive filler regex")
    })
}

fn aggressive_code_safe_filler_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:,\s*)?\b(?:you\s+know|basically|literally|i\s+mean)\b(?:\s*,)?")
            .expect("valid aggressive code-safe filler regex")
    })
}

fn cleanup_after_filler_removal(text: &str) -> String {
    static SPACE_BEFORE_PUNCT: OnceLock<Regex> = OnceLock::new();
    static DOUBLE_COMMA: OnceLock<Regex> = OnceLock::new();
    let space_punct =
        SPACE_BEFORE_PUNCT.get_or_init(|| Regex::new(r"\s+([,.!?;:])").expect("valid regex"));
    let dbl_comma = DOUBLE_COMMA.get_or_init(|| Regex::new(r",\s*,").expect("valid regex"));

    let s = multi_space_regex().replace_all(text, " ");
    let s = space_punct.replace_all(&s, "$1");
    let s = dbl_comma.replace_all(&s, ",");
    s.trim()
        .trim_start_matches([',', ' '])
        .trim()
        .to_string()
}

fn remove_fillers(text: &str, level: FillerLevel, category: AppCategory) -> String {
    let is_code_app = matches!(category, AppCategory::Ide | AppCategory::Terminal);
    let s = match level {
        FillerLevel::Off => return text.to_string(),
        FillerLevel::Light => light_filler_regex().replace_all(text, " ").to_string(),
        FillerLevel::Standard => {
            let tmp = if is_code_app {
                text.to_string()
            } else {
                standard_leading_filler_regex()
                    .replace_all(text, "$1")
                    .to_string()
            };
            standard_hesitation_regex().replace_all(&tmp, " ").to_string()
        }
        FillerLevel::Aggressive => {
            let tmp = if is_code_app {
                text.to_string()
            } else {
                standard_leading_filler_regex()
                    .replace_all(text, "$1")
                    .to_string()
            };
            let tmp = standard_hesitation_regex().replace_all(&tmp, " ");
            if is_code_app {
                aggressive_code_safe_filler_regex()
                    .replace_all(&tmp, " ")
                    .to_string()
            } else {
                aggressive_filler_regex().replace_all(&tmp, " ").to_string()
            }
        }
    };
    cleanup_after_filler_removal(&s)
}

// ---------- Stage 5: Spoken Formatting & Smart Lists ----------

fn spoken_formatting_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r"(?i)\b(?:new\s+paragraph|new\s+line|newline|bullet\s+point|question\s+mark|exclamation\s+point|exclamation\s+mark|open\s+parenthesis|open\s+paren|close\s+parenthesis|close\s+paren|semicolon|colon|comma|period|dash)\b",
        )
        .expect("valid spoken formatting regex")
    })
}

fn apply_spoken_formatting(text: &str) -> String {
    let replaced = spoken_formatting_regex().replace_all(text, |caps: &regex::Captures<'_>| {
        let token = multi_space_regex()
            .replace_all(&caps[0].to_ascii_lowercase(), " ")
            .to_string();
        match token.as_str() {
            "new paragraph" => "\n\n",
            "new line" | "newline" => "\n",
            "bullet point" => "\n- ",
            "question mark" => "?",
            "exclamation point" | "exclamation mark" => "!",
            "open parenthesis" | "open paren" => "(",
            "close parenthesis" | "close paren" => ")",
            "semicolon" => ";",
            "colon" => ":",
            "comma" => ",",
            "period" => ".",
            "dash" => " - ",
            _ => "",
        }
    });

    static SPACE_BEFORE_PUNCT: OnceLock<Regex> = OnceLock::new();
    static SPACE_AFTER_OPEN_PAREN: OnceLock<Regex> = OnceLock::new();
    static DUP_COMMA_DOT: OnceLock<Regex> = OnceLock::new();
    static SPACE_AROUND_NL: OnceLock<Regex> = OnceLock::new();

    let sp_punct =
        SPACE_BEFORE_PUNCT.get_or_init(|| Regex::new(r"[ \t]+([,?!:;)\.])").expect("valid regex"));
    let sp_paren = SPACE_AFTER_OPEN_PAREN.get_or_init(|| Regex::new(r"\([ \t]+").expect("valid"));
    let dup = DUP_COMMA_DOT.get_or_init(|| Regex::new(r"([,?!:;])\s*[,?!:;.]").expect("valid"));
    let nl_sp = SPACE_AROUND_NL.get_or_init(|| Regex::new(r"[ \t]*\n[ \t]*").expect("valid"));

    let s = sp_punct.replace_all(&replaced, "$1");
    let s = sp_paren.replace_all(&s, "(");
    let s = dup.replace_all(&s, "$1");
    let s = nl_sp.replace_all(&s, "\n");

    // Re-add space after "- " at line start if nl_sp stripped it (it won't strip after '-' since it's after '\n').
    // Collapse multiple spaces on lines and strip leading newline from initial "bullet point".
    let s = multi_space_regex().replace_all(&s, " ");
    let s = s.trim_start_matches('\n');
    s.trim_matches([' ', '\t']).to_string()
}

fn number_word_to_usize(word: &str) -> Option<usize> {
    match word.to_ascii_lowercase().as_str() {
        "one" | "1" => Some(1),
        "two" | "2" => Some(2),
        "three" | "3" => Some(3),
        "four" | "4" => Some(4),
        "five" | "5" => Some(5),
        "six" | "6" => Some(6),
        "seven" | "7" => Some(7),
        "eight" | "8" => Some(8),
        "nine" | "9" => Some(9),
        "ten" | "10" => Some(10),
        _ => None,
    }
}

fn ordinal_word_to_usize(word: &str) -> Option<usize> {
    match word.to_ascii_lowercase().as_str() {
        "first" => Some(1),
        "second" => Some(2),
        "third" => Some(3),
        "fourth" => Some(4),
        "fifth" => Some(5),
        _ => None,
    }
}

fn number_list_marker_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|([.;,!?])\s+|\n\s*|\s+)\bnumber\s+(one|two|three|four|five|six|seven|eight|nine|ten|\d+)\b[,:\s]*")
            .expect("valid number list regex")
    })
}

fn ordinal_list_marker_regex() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(r"(?i)(?:^|([.;,!?\n])\s*)\b(first|second|third|fourth|fifth)\b[,:\s]+")
            .expect("valid ordinal list regex")
    })
}

fn format_list_markers(
    text: &str,
    re: &Regex,
    parse_num: fn(&str) -> Option<usize>,
    allow_across_paragraphs: bool,
) -> Option<String> {
    struct Marker {
        sep_start: usize,
        keep_sep: Option<char>,
        body_start: usize,
        num: usize,
    }

    let mut markers: Vec<Marker> = Vec::new();
    for caps in re.captures_iter(text) {
        let full = caps.get(0)?;
        let sep_char = caps.get(1).and_then(|m| m.as_str().chars().next());
        let keep_sep = sep_char.filter(|c| matches!(c, '.' | '!' | '?'));
        let num_match = caps.get(2)?;
        if let Some(num) = parse_num(num_match.as_str()) {
            markers.push(Marker {
                sep_start: full.start(),
                keep_sep,
                body_start: full.end(),
                num,
            });
        }
    }

    if markers.len() < 2 || markers[0].num != 1 || markers[1].num != 2 {
        return None;
    }

    let mut seq: Vec<&Marker> = Vec::new();
    let mut expected = 1usize;
    for m in &markers {
        if m.num == expected {
            seq.push(m);
            expected += 1;
        }
    }
    if seq.len() < 2 {
        return None;
    }

    if !allow_across_paragraphs && text[seq[0].body_start..seq.last()?.body_start].contains("\n\n")
    {
        return None;
    }

    let mut out = String::new();
    let preamble = text[..seq[0].sep_start].trim_end_matches([' ', ',', ':', ';']);
    if !preamble.is_empty() {
        out.push_str(preamble.trim());
        out.push('\n');
    }

    for i in 0..seq.len() {
        let body_start = seq[i].body_start;
        let (body_end, trailing_punct) = if i + 1 < seq.len() {
            (seq[i + 1].sep_start, seq[i + 1].keep_sep)
        } else {
            (text.len(), None)
        };
        let item = text[body_start..body_end]
            .trim()
            .trim_end_matches([',', ';'])
            .trim();
        if i > 0 {
            out.push('\n');
        }
        out.push_str(&format!("{}. {}", seq[i].num, item));
        if let Some(p) = trailing_punct {
            if !item.ends_with(['.', '!', '?']) {
                out.push(p);
            }
        }
    }

    Some(out)
}

fn apply_smart_lists(text: &str) -> String {
    if let Some(formatted) =
        format_list_markers(text, number_list_marker_regex(), number_word_to_usize, true)
    {
        return formatted;
    }
    if let Some(formatted) = format_list_markers(
        text,
        ordinal_list_marker_regex(),
        ordinal_word_to_usize,
        false,
    ) {
        return formatted;
    }
    text.to_string()
}

// ---------- Stage 6 & 7: Boundary-Safe Span Replacement ----------

fn is_word_boundary_char(c: char) -> bool {
    !c.is_alphanumeric() && c != '_'
}

fn replace_phrases_case_insensitive(text: &str, pairs: &[(&str, &str)]) -> String {
    if pairs.is_empty() || text.is_empty() {
        return text.to_string();
    }

    // Sort longest needle first.
    let mut sorted: Vec<(&str, &str)> = pairs
        .iter()
        .copied()
        .filter(|(needle, _)| !needle.trim().is_empty())
        .collect();
    sorted.sort_by_key(|a| std::cmp::Reverse(a.0.len()));

    let mut replacements: Vec<(usize, usize, &str)> = Vec::new();
    let lower_text = text.to_ascii_lowercase();

    for (needle, replacement) in sorted {
        let needle_lower = needle.trim().to_ascii_lowercase();
        if needle_lower.is_empty() {
            continue;
        }
        let mut pos = 0;
        while let Some(rel) = lower_text[pos..].find(&needle_lower) {
            let start = pos + rel;
            let end = start + needle_lower.len();

            // Verify char boundaries on original `text` (safe if ASCII lowercase preserved byte len;
            // guard with `is_char_boundary` for arbitrary Unicode).
            if text.is_char_boundary(start) && text.is_char_boundary(end) {
                let prev_ok = start == 0
                    || text[..start]
                        .chars()
                        .next_back()
                        .is_none_or(is_word_boundary_char);
                let next_ok = end == text.len()
                    || text[end..].chars().next().is_none_or(is_word_boundary_char);

                let overlaps = replacements
                    .iter()
                    .any(|&(rs, re, _)| !(end <= rs || start >= re));

                if prev_ok && next_ok && !overlaps {
                    replacements.push((start, end, replacement));
                }
            }

            let step = lower_text[start..]
                .chars()
                .next()
                .map(|c| c.len_utf8())
                .unwrap_or(1);
            pos = start + step;
        }
    }

    if replacements.is_empty() {
        return text.to_string();
    }

    replacements.sort_by_key(|r| r.0);

    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (start, end, repl) in replacements {
        out.push_str(&text[cursor..start]);
        out.push_str(repl);
        cursor = end;
    }
    out.push_str(&text[cursor..]);
    out
}

fn apply_dictionary(text: &str, dict: &[DictionaryEntry]) -> String {
    let mut pairs: Vec<(&str, &str)> = Vec::new();
    for entry in dict {
        let term = entry.term.trim();
        if term.is_empty() {
            continue;
        }
        pairs.push((term, term));
        for alias in &entry.aliases {
            let a = alias.trim();
            if !a.is_empty() {
                pairs.push((a, term));
            }
        }
    }
    replace_phrases_case_insensitive(text, &pairs)
}

fn apply_snippets(text: &str, snippets: &[crate::config::SnippetEntry]) -> String {
    let pairs: Vec<(&str, &str)> = snippets
        .iter()
        .filter(|s| !s.trigger.trim().is_empty())
        .map(|s| (s.trigger.as_str(), s.expansion.as_str()))
        .collect();
    replace_phrases_case_insensitive(text, &pairs)
}

// ---------- Stage 8: App-Category Style Polish ----------

fn find_matching_app_style<'a>(
    process_name: &str,
    rules: &'a [AppStyleRule],
) -> Option<&'a AppStyleRule> {
    let proc_lower = process_name.to_ascii_lowercase();
    if proc_lower.is_empty() {
        return None;
    }
    rules.iter().find(|r| {
        let pat = r.process_contains.trim().to_ascii_lowercase();
        !pat.is_empty() && proc_lower.contains(&pat)
    })
}

fn capitalize_sentences(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut cap_next = true;
    let mut chars = text.chars().peekable();

    while let Some(c) = chars.next() {
        if cap_next && c.is_ascii_alphabetic() {
            out.push(c.to_ascii_uppercase());
            cap_next = false;
        } else {
            out.push(c);
            if matches!(c, '.' | '!' | '?') {
                if matches!(chars.peek(), Some(' ' | '\n')) {
                    cap_next = true;
                }
            } else if c == '\n' {
                cap_next = true;
            } else if !c.is_whitespace() && !matches!(c, '"' | '\'' | '(' | '-') {
                cap_next = false;
            }
        }
    }
    out
}

fn starts_with_capitalized_dict_term(text: &str, dict: &[DictionaryEntry]) -> bool {
    let first_word = text.split_whitespace().next().unwrap_or("");
    let bare = first_word.trim_matches(|c: char| !c.is_alphanumeric());
    dict.iter().any(|d| {
        let term = d.term.trim();
        term == bare && term.chars().next().is_some_and(|c| c.is_uppercase())
    })
}

fn lowercase_prose_lead(text: &str, dict: &[DictionaryEntry]) -> String {
    if starts_with_capitalized_dict_term(text, dict) {
        return text.to_string();
    }
    let mut chars = text.chars();
    let Some(first) = chars.next() else {
        return String::new();
    };
    if !first.is_ascii_uppercase() {
        return text.to_string();
    }
    // Preserve all-caps acronyms like "SSH", "GIT", "CD"
    if let Some(second) = chars.next() {
        if second.is_ascii_uppercase() {
            return text.to_string();
        }
        let mut out = String::with_capacity(text.len());
        out.push(first.to_ascii_lowercase());
        out.push(second);
        out.push_str(chars.as_str());
        out
    } else {
        text.to_string()
    }
}

fn is_single_sentence_trailing_period(out: &str) -> bool {
    if out.contains('\n') || !out.ends_with('.') || out.ends_with("..") {
        return false;
    }
    let before_dot = &out[..out.len() - 1];
    // Keep trailing period on multi-sentence text or abbreviations like "e.g." / "i.e."
    if before_dot.contains(". ") || before_dot.contains("! ") || before_dot.contains("? ") {
        return false;
    }
    let last_token = out.split_whitespace().next_back().unwrap_or("");
    let inner = last_token.trim_end_matches('.');
    // Short abbreviation with internal dot like "e.g" or "U.S"
    !(inner.contains('.') && inner.len() <= 5)
}

fn apply_app_style(
    text: &str,
    category: AppCategory,
    rule: Option<&AppStyleRule>,
    dict: &[DictionaryEntry],
) -> String {
    let mut out = NoExpand(text).0.to_string();
    out = out.trim().to_string();

    match category {
        AppCategory::Terminal => {
            out = out.trim_end_matches(['\r', '\n']).to_string();
            // Drop lone trailing period on single-line terminal commands (preserve `..`, `./foo`, etc.)
            if !out.contains('\n') && out.ends_with('.') && !out.ends_with("..") {
                let before_dot = &out[..out.len() - 1];
                if !before_dot.contains('.') {
                    out = before_dot.to_string();
                }
            }
            out = lowercase_prose_lead(&out, dict);
        }
        AppCategory::Ide => {
            // Preserve casing and code identifiers.
        }
        AppCategory::Chat => {
            // Drop lone trailing period on short single-line chat messages.
            if out.len() <= 120 && is_single_sentence_trailing_period(&out) {
                out.pop();
            }
        }
        AppCategory::Email | AppCategory::Document => {
            out = capitalize_sentences(&out);
            let is_list = out.contains("\n- ") || out.starts_with("- ") || out.starts_with("1. ");
            if !is_list
                && !out.is_empty()
                && !out.ends_with(['.', '!', '?', ':', ';', ')', '"', '\'', '\n'])
            {
                out.push('.');
            }
        }
        AppCategory::Browser | AppCategory::PasswordManager | AppCategory::General => {}
    }

    if let Some(r) = rule {
        if r.force_lowercase {
            out = out.to_lowercase();
        }
        if r.trim_trailing_period && out.ends_with('.') && !out.ends_with("..") {
            out.pop();
        }
        if r.strip_trailing_newline {
            out = out.trim_end_matches(['\r', '\n']).to_string();
        }
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::SnippetEntry;

    fn make_ctx(proc_name: &str, cat: AppCategory) -> (ForegroundContext, SensitivityVerdict) {
        (
            ForegroundContext {
                process_name: proc_name.to_string(),
                is_editable: true,
                ..Default::default()
            },
            SensitivityVerdict {
                is_sensitive: false,
                reasons: vec![],
                category: cat,
            },
        )
    }

    fn run(raw: &str, proc_name: &str, cat: AppCategory, cfg: &DictationConfig) -> PostProcessOutput {
        let (ctx, verdict) = make_ctx(proc_name, cat);
        process_transcript(
            &PostProcessInput {
                raw_text: raw,
                context: &ctx,
                verdict: &verdict,
                command_mode: false,
            },
            cfg,
        )
    }

    #[test]
    fn empty_and_whitespace_inputs_return_empty() {
        let cfg = DictationConfig::default();
        assert_eq!(
            run("", "notepad.exe", AppCategory::Document, &cfg),
            PostProcessOutput::Empty
        );
        assert_eq!(
            run("   \t\n  ", "notepad.exe", AppCategory::Document, &cfg),
            PostProcessOutput::Empty
        );
    }

    #[test]
    fn hallucination_filter_drops_silence_and_youtube_outros() {
        let cfg = DictationConfig::default();
        assert_eq!(
            run("[BLANK_AUDIO]", "notepad.exe", AppCategory::Document, &cfg),
            PostProcessOutput::Empty
        );
        assert_eq!(
            run(
                "  (music) [MUSIC] (laughter)  ",
                "notepad.exe",
                AppCategory::Document,
                &cfg
            ),
            PostProcessOutput::Empty
        );
        assert_eq!(
            run(
                "Thank you for watching.",
                "notepad.exe",
                AppCategory::Document,
                &cfg
            ),
            PostProcessOutput::Empty
        );
        assert_eq!(
            run(
                "Thanks for watching!",
                "notepad.exe",
                AppCategory::Document,
                &cfg
            ),
            PostProcessOutput::Empty
        );
        // Real dictation containing "thank you" is preserved.
        assert_eq!(
            run(
                "Thank you for the update",
                "outlook.exe",
                AppCategory::Email,
                &cfg
            ),
            PostProcessOutput::InsertText("Thank you for the update.".to_string())
        );
    }

    #[test]
    fn voice_commands_work_via_command_mode_and_wake_prefix() {
        let cfg = DictationConfig::default();
        let (ctx, verdict) = make_ctx("notepad.exe", AppCategory::Document);

        let out1 = process_transcript(
            &PostProcessInput {
                raw_text: "Delete last dictation.",
                context: &ctx,
                verdict: &verdict,
                command_mode: true,
            },
            &cfg,
        );
        assert_eq!(
            out1,
            PostProcessOutput::ExecuteCommand(VoiceCommand::DeleteLastDictation)
        );

        let out2 = run(
            "flow command, wrap in backticks",
            "Code.exe",
            AppCategory::Ide,
            &cfg,
        );
        assert_eq!(
            out2,
            PostProcessOutput::ExecuteCommand(VoiceCommand::TransformSelection(
                SelectionTransform::WrapBackticks
            ))
        );

        let out3 = run(
            "Hey Flow: make this more concise please",
            "outlook.exe",
            AppCategory::Email,
            &cfg,
        );
        assert_eq!(
            out3,
            PostProcessOutput::ExecuteCommand(VoiceCommand::TransformSelection(
                SelectionTransform::CloudRewrite {
                    instruction: "make this more concise please".to_string()
                }
            ))
        );
    }

    #[test]
    fn voice_commands_cover_all_built_in_variants() {
        let cfg = DictationConfig::default();
        let (ctx, verdict) = make_ctx("notepad.exe", AppCategory::Document);
        let cases = [
            ("undo", VoiceCommand::Undo),
            ("select all", VoiceCommand::SelectAll),
            ("copy", VoiceCommand::Copy),
            ("paste", VoiceCommand::Paste),
            ("new line", VoiceCommand::NewLine),
            (
                "uppercase",
                VoiceCommand::TransformSelection(SelectionTransform::Uppercase),
            ),
            (
                "lowercase",
                VoiceCommand::TransformSelection(SelectionTransform::Lowercase),
            ),
            (
                "title case",
                VoiceCommand::TransformSelection(SelectionTransform::TitleCase),
            ),
            (
                "bullet list",
                VoiceCommand::TransformSelection(SelectionTransform::BulletList),
            ),
            (
                "numbered list",
                VoiceCommand::TransformSelection(SelectionTransform::NumberedList),
            ),
            (
                "wrap quotes",
                VoiceCommand::TransformSelection(SelectionTransform::WrapQuotes),
            ),
            (
                "trim whitespace",
                VoiceCommand::TransformSelection(SelectionTransform::TrimWhitespace),
            ),
            (
                "delete selection",
                VoiceCommand::TransformSelection(SelectionTransform::DeleteSelection),
            ),
        ];

        for (raw, expected) in cases {
            let out = process_transcript(
                &PostProcessInput {
                    raw_text: raw,
                    context: &ctx,
                    verdict: &verdict,
                    command_mode: true,
                },
                &cfg,
            );
            assert_eq!(out, PostProcessOutput::ExecuteCommand(expected), "raw={raw}");
        }
    }

    #[test]
    fn spoken_self_correction_backtracks_cleanly() {
        let cfg = DictationConfig::default();

        assert_eq!(
            run(
                "Let's meet at two, scratch that, three",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText("three".to_string())
        );
        assert_eq!(
            run(
                "Send it to Bob, actually wait, send it to Alice",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText("send it to Alice".to_string())
        );
        assert_eq!(
            run(
                "Let's deploy Friday, no wait, Monday",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText("Monday".to_string())
        );
        assert_eq!(
            run(
                "Call John, I mean, Jane",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText("Jane".to_string())
        );
        assert_eq!(
            run(
                "Delete the database never mind",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::Empty
        );
        // Non-correction "what I mean" is preserved.
        assert_eq!(
            run(
                "What I mean is we should ship it",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText("What I mean is we should ship it".to_string())
        );
    }

    #[test]
    fn self_correction_chaining_and_disabled_toggle() {
        let mut cfg = DictationConfig::default();
        assert_eq!(
            run(
                "Meet at one, scratch that, two, no wait, three",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText("three".to_string())
        );

        cfg.enable_self_correction = false;
        assert_eq!(
            run(
                "Meet at one, scratch that, two",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText("Meet at one, scratch that, two".to_string())
        );
    }

    #[test]
    fn filler_removal_respects_levels_and_preserves_code_terms() {
        let mut cfg = DictationConfig {
            filler_level: FillerLevel::Off,
            ..Default::default()
        };
        assert_eq!(
            run(
                "Um, basically, I like it",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText("Um, basically, I like it".to_string())
        );

        cfg.filler_level = FillerLevel::Light;
        assert_eq!(
            run(
                "Um, I, uh, basically think so",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText("I basically think so".to_string())
        );

        cfg.filler_level = FillerLevel::Standard;
        assert_eq!(
            run(
                "Well, hmm, I think so",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText("I think so".to_string())
        );

        cfg.filler_level = FillerLevel::Aggressive;
        assert_eq!(
            run(
                "You know, it is literally, sort of, ready",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText("it is ready".to_string())
        );

        // In IDE/Terminal, code-relevant words like "like", "sort of", "kind of" are preserved.
        assert_eq!(
            run(
                "Um select where name like foo",
                "Code.exe",
                AppCategory::Ide,
                &cfg
            ),
            PostProcessOutput::InsertText("select where name like foo".to_string())
        );
    }

    #[test]
    fn spoken_formatting_and_smart_lists() {
        let cfg = DictationConfig::default();

        assert_eq!(
            run(
                "hello comma world question mark new line next open paren test close paren",
                "chrome.exe",
                AppCategory::Browser,
                &cfg
            ),
            PostProcessOutput::InsertText("hello, world?\nnext (test)".to_string())
        );

        assert_eq!(
            run(
                "number one buy milk number two walk dog number three sleep",
                "notepad.exe",
                AppCategory::Document,
                &cfg
            ),
            PostProcessOutput::InsertText("1. Buy milk\n2. Walk dog\n3. Sleep".to_string())
        );

        assert_eq!(
            run(
                "First, check logs. Second, run tests.",
                "notepad.exe",
                AppCategory::Document,
                &cfg
            ),
            PostProcessOutput::InsertText("1. Check logs.\n2. Run tests.".to_string())
        );
    }

    #[test]
    fn spoken_formatting_bullets_and_paragraphs() {
        let cfg = DictationConfig::default();
        assert_eq!(
            run(
                "bullet point alpha bullet point beta",
                "notepad.exe",
                AppCategory::Document,
                &cfg
            ),
            PostProcessOutput::InsertText("- Alpha\n- Beta".to_string())
        );
        assert_eq!(
            run(
                "first paragraph period new paragraph second paragraph",
                "chrome.exe",
                AppCategory::Browser,
                &cfg
            ),
            PostProcessOutput::InsertText("first paragraph.\n\nsecond paragraph".to_string())
        );
    }

    #[test]
    fn smart_lists_preserve_non_list_prose_ordinals() {
        let cfg = DictationConfig::default();
        assert_eq!(
            run(
                "The first car was fast and the second car was blue.",
                "chrome.exe",
                AppCategory::Browser,
                &cfg
            ),
            PostProcessOutput::InsertText(
                "The first car was fast and the second car was blue.".to_string()
            )
        );
    }

    #[test]
    fn dictionary_snippets_and_whisper_prompt_builder() {
        let cfg = DictationConfig {
            dictionary: vec![
                DictionaryEntry {
                    term: "FlowKey".to_string(),
                    aliases: vec!["flow key".to_string(), "floki".to_string()],
                },
                DictionaryEntry {
                    term: "Kubernetes".to_string(),
                    aliases: vec!["k8s".to_string()],
                },
            ],
            snippets: vec![SnippetEntry {
                trigger: "my email".to_string(),
                expansion: "rico@example.com ($100)".to_string(),
            }],
            ..Default::default()
        };

        let prompt = build_whisper_prompt(&cfg.dictionary, 220);
        assert_eq!(prompt, "FlowKey, Kubernetes");
        assert_eq!(build_whisper_prompt(&cfg.dictionary, 10), "FlowKey");
        assert_eq!(build_whisper_prompt(&cfg.dictionary, 0), "");

        assert_eq!(
            run(
                "send floki logs to my email.",
                "slack.exe",
                AppCategory::Chat,
                &cfg
            ),
            PostProcessOutput::InsertText(
                "send FlowKey logs to rico@example.com ($100)".to_string()
            )
        );
    }

    #[test]
    fn dictionary_longest_match_and_symbol_terms() {
        let cfg = DictationConfig {
            dictionary: vec![
                DictionaryEntry {
                    term: "GitHub".to_string(),
                    aliases: vec!["git hub".to_string()],
                },
                DictionaryEntry {
                    term: "GitHub Actions".to_string(),
                    aliases: vec!["github actions".to_string(), "git hub actions".to_string()],
                },
                DictionaryEntry {
                    term: "C++".to_string(),
                    aliases: vec!["c plus plus".to_string()],
                },
            ],
            ..Default::default()
        };

        assert_eq!(
            run(
                "run git hub actions for c plus plus",
                "Code.exe",
                AppCategory::Ide,
                &cfg
            ),
            PostProcessOutput::InsertText("run GitHub Actions for C++".to_string())
        );
    }

    #[test]
    fn snippets_preserve_surrounding_punctuation() {
        let cfg = DictationConfig {
            snippets: vec![SnippetEntry {
                trigger: "calendar link".to_string(),
                expansion: "https://cal.example.com/rico".to_string(),
            }],
            ..Default::default()
        };

        assert_eq!(
            run(
                "Here is my calendar link, let me know!",
                "chrome.exe",
                AppCategory::Browser,
                &cfg
            ),
            PostProcessOutput::InsertText(
                "Here is my https://cal.example.com/rico, let me know!".to_string()
            )
        );
    }

    #[test]
    fn app_category_styles_and_custom_rules() {
        let mut cfg = DictationConfig::default();

        // Terminal: lowercase prose lead & drop lone trailing period
        assert_eq!(
            run("Git status.", "wt.exe", AppCategory::Terminal, &cfg),
            PostProcessOutput::InsertText("git status".to_string())
        );

        // Chat: drop lone trailing period on short message
        assert_eq!(
            run("Sounds good to me.", "Discord.exe", AppCategory::Chat, &cfg),
            PostProcessOutput::InsertText("Sounds good to me".to_string())
        );

        // Email: capitalize sentence & add terminal period
        assert_eq!(
            run("please review this", "outlook.exe", AppCategory::Email, &cfg),
            PostProcessOutput::InsertText("Please review this.".to_string())
        );

        // Custom AppStyleRule override
        cfg.app_styles.push(AppStyleRule {
            process_contains: "slack".to_string(),
            force_lowercase: true,
            trim_trailing_period: true,
            disable_fillers: true,
            strip_trailing_newline: true,
        });
        assert_eq!(
            run("Um, Hello World.", "Slack.exe", AppCategory::Chat, &cfg),
            PostProcessOutput::InsertText("um, hello world".to_string())
        );
    }

    #[test]
    fn ide_preserves_casing_and_email_keeps_question_mark() {
        let cfg = DictationConfig::default();
        assert_eq!(
            run("camelCaseFn()", "Code.exe", AppCategory::Ide, &cfg),
            PostProcessOutput::InsertText("camelCaseFn()".to_string())
        );
        assert_eq!(
            run("are we ready?", "outlook.exe", AppCategory::Email, &cfg),
            PostProcessOutput::InsertText("Are we ready?".to_string())
        );
    }
}
