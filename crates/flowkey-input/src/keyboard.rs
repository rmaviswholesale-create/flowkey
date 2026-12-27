use flowkey_core::config::KeyboardViewMode;

use crate::debouncer::{VK_BACK, VK_SPACE};

const VK_TAB: u16 = 0x09;
const VK_RETURN: u16 = 0x0D;
const VK_SHIFT: u16 = 0x10;
const VK_CONTROL: u16 = 0x11;
const VK_MENU: u16 = 0x12;
const VK_LEFT: u16 = 0x25;
const VK_UP: u16 = 0x26;
const VK_RIGHT: u16 = 0x27;
const VK_DOWN: u16 = 0x28;
const VK_V: u16 = 0x56;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyAction {
    Unicode(char),
    VirtualKey(u16),
    Chord { modifiers: Vec<u16>, vk: u16 },
    ToggleShift,
    ToggleCaps,
    ToggleCtrl,
    ToggleAlt,
    SwitchMode(KeyboardViewMode),
    ToggleDictation,
    UndoLast,
    CloseKeyboard,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyAccent {
    Normal,
    Primary,
    Accent,
    Danger,
    SpaceRescue,
    Modifier,
}

#[derive(Debug, Clone, PartialEq)]
pub struct KeyCap {
    pub id: &'static str,
    pub label: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
    pub action: KeyAction,
    pub accent: KeyAccent,
    pub active: bool,
    pub repeatable: bool,
}

#[derive(Debug, Clone)]
pub struct FloatingKeyboardModel {
    mode: KeyboardViewMode,
    shift: bool,
    caps: bool,
    ctrl: bool,
    alt: bool,
    keys: Vec<KeyCap>,
}

impl FloatingKeyboardModel {
    pub fn new(mode: KeyboardViewMode) -> Self {
        let mut model = Self {
            mode,
            shift: false,
            caps: false,
            ctrl: false,
            alt: false,
            keys: Vec::new(),
        };
        model.rebuild_keys();
        model
    }

    pub fn mode(&self) -> KeyboardViewMode {
        self.mode
    }

    pub fn set_mode(&mut self, mode: KeyboardViewMode) {
        self.mode = mode;
        self.rebuild_keys();
    }

    pub fn dimensions(&self) -> (f32, f32) {
        match self.mode {
            KeyboardViewMode::CompactRescue => (364.0, 58.0),
            KeyboardViewMode::FullQwerty | KeyboardViewMode::Symbols => (668.0, 232.0),
        }
    }

    pub fn keys(&self) -> &[KeyCap] {
        &self.keys
    }

    pub fn shift_active(&self) -> bool {
        self.shift
    }

    pub fn caps_active(&self) -> bool {
        self.caps
    }

    pub fn ctrl_active(&self) -> bool {
        self.ctrl
    }

    pub fn alt_active(&self) -> bool {
        self.alt
    }

    pub fn hit_test(&self, x: f32, y: f32) -> Option<usize> {
        self.keys
            .iter()
            .position(|k| x >= k.x && x < k.x + k.w && y >= k.y && y < k.y + k.h)
    }

    pub fn press_key(&mut self, index: usize) -> Vec<KeyAction> {
        let Some(action) = self.keys.get(index).map(|k| k.action.clone()) else {
            return Vec::new();
        };

        match action {
            KeyAction::ToggleShift => {
                if self.caps {
                    self.caps = false;
                    self.shift = false;
                } else if self.shift {
                    self.shift = false;
                    self.caps = true;
                } else {
                    self.shift = true;
                }
                self.rebuild_keys();
                Vec::new()
            }
            KeyAction::ToggleCaps => {
                self.caps = !self.caps;
                self.shift = false;
                self.rebuild_keys();
                Vec::new()
            }
            KeyAction::ToggleCtrl => {
                self.ctrl = !self.ctrl;
                self.rebuild_keys();
                Vec::new()
            }
            KeyAction::ToggleAlt => {
                self.alt = !self.alt;
                self.rebuild_keys();
                Vec::new()
            }
            KeyAction::SwitchMode(target) => {
                self.set_mode(target);
                vec![KeyAction::SwitchMode(target)]
            }
            KeyAction::ToggleDictation | KeyAction::UndoLast | KeyAction::CloseKeyboard => {
                vec![action]
            }
            KeyAction::Unicode(ch) => {
                let result = if self.ctrl || self.alt {
                    let mut modifiers = self.active_chord_modifiers();
                    if let Some(vk) = unicode_to_win32_vk(ch) {
                        vec![KeyAction::Chord { modifiers, vk }]
                    } else {
                        modifiers.clear();
                        vec![KeyAction::Unicode(ch)]
                    }
                } else if (self.shift || self.caps) && ch.is_ascii_alphabetic() {
                    vec![KeyAction::Unicode(ch.to_ascii_uppercase())]
                } else {
                    vec![KeyAction::Unicode(ch)]
                };
                self.release_one_shot_modifiers();
                result
            }
            KeyAction::VirtualKey(vk) => {
                let result = if self.ctrl || self.alt {
                    let modifiers = self.active_chord_modifiers();
                    vec![KeyAction::Chord { modifiers, vk }]
                } else {
                    vec![KeyAction::VirtualKey(vk)]
                };
                self.release_one_shot_modifiers();
                result
            }
            KeyAction::Chord { mut modifiers, vk } => {
                for extra in self.active_chord_modifiers() {
                    if !modifiers.contains(&extra) {
                        modifiers.push(extra);
                    }
                }
                self.release_one_shot_modifiers();
                vec![KeyAction::Chord { modifiers, vk }]
            }
        }
    }

    fn active_chord_modifiers(&self) -> Vec<u16> {
        let mut modifiers = Vec::new();
        if self.ctrl {
            modifiers.push(VK_CONTROL);
        }
        if self.alt {
            modifiers.push(VK_MENU);
        }
        if self.shift {
            modifiers.push(VK_SHIFT);
        }
        modifiers
    }

    fn release_one_shot_modifiers(&mut self) {
        if self.shift || self.ctrl || self.alt {
            self.shift = false;
            self.ctrl = false;
            self.alt = false;
            self.rebuild_keys();
        }
    }

    fn rebuild_keys(&mut self) {
        self.keys = match self.mode {
            KeyboardViewMode::CompactRescue => build_compact_rescue(),
            KeyboardViewMode::FullQwerty => {
                build_full_qwerty(self.shift, self.caps, self.ctrl, self.alt)
            }
            KeyboardViewMode::Symbols => build_symbols(),
        };
    }
}

fn unicode_to_win32_vk(ch: char) -> Option<u16> {
    match ch {
        'a'..='z' | 'A'..='Z' => Some(ch.to_ascii_uppercase() as u16),
        '0'..='9' => Some(ch as u16),
        ' ' => Some(VK_SPACE),
        ';' | ':' => Some(0xBA),
        '=' | '+' => Some(0xBB),
        ',' | '<' => Some(0xBC),
        '-' | '_' => Some(0xBD),
        '.' | '>' => Some(0xBE),
        '/' | '?' => Some(0xBF),
        '`' | '~' => Some(0xC0),
        '[' | '{' => Some(0xDB),
        '\\' | '|' => Some(0xDC),
        ']' | '}' => Some(0xDD),
        '\'' | '"' => Some(0xDE),
        _ => None,
    }
}

#[allow(clippy::too_many_arguments)]
fn make_key(
    id: &'static str,
    label: impl Into<String>,
    x: f32,
    y: f32,
    w: f32,
    h: f32,
    action: KeyAction,
    accent: KeyAccent,
    active: bool,
    repeatable: bool,
) -> KeyCap {
    KeyCap {
        id,
        label: label.into(),
        x,
        y,
        w,
        h,
        action,
        accent,
        active,
        repeatable,
    }
}

fn build_compact_rescue() -> Vec<KeyCap> {
    let y = 6.0;
    let h = 46.0;
    let gap = 4.0;
    let mut x = 6.0;

    let specs: [(&'static str, &str, f32, KeyAction, KeyAccent, bool); 9] = [
        (
            "space",
            "SPACE",
            80.0,
            KeyAction::VirtualKey(VK_SPACE),
            KeyAccent::SpaceRescue,
            true,
        ),
        (
            "backspace",
            "⌫",
            32.0,
            KeyAction::VirtualKey(VK_BACK),
            KeyAccent::Normal,
            true,
        ),
        (
            "word_backspace",
            "W⌫",
            32.0,
            KeyAction::Chord {
                modifiers: vec![VK_CONTROL],
                vk: VK_BACK,
            },
            KeyAccent::Normal,
            false,
        ),
        (
            "enter",
            "↵",
            28.0,
            KeyAction::VirtualKey(VK_RETURN),
            KeyAccent::Accent,
            false,
        ),
        (
            "tab",
            "⇥",
            26.0,
            KeyAction::VirtualKey(VK_TAB),
            KeyAccent::Normal,
            false,
        ),
        ("undo", "↶", 26.0, KeyAction::UndoLast, KeyAccent::Normal, false),
        (
            "paste",
            "Paste",
            32.0,
            KeyAction::Chord {
                modifiers: vec![VK_CONTROL],
                vk: VK_V,
            },
            KeyAccent::Normal,
            false,
        ),
        (
            "mic",
            "Mic",
            32.0,
            KeyAction::ToggleDictation,
            KeyAccent::Primary,
            false,
        ),
        (
            "mode_full",
            "Full",
            32.0,
            KeyAction::SwitchMode(KeyboardViewMode::FullQwerty),
            KeyAccent::Accent,
            false,
        ),
    ];

    let mut keys = Vec::with_capacity(specs.len());
    for (id, label, w, action, accent, repeatable) in specs {
        keys.push(make_key(id, label, x, y, w, h, action, accent, false, repeatable));
        x += w + gap;
    }
    keys
}

fn build_header(secondary_mode_id: &'static str, secondary_label: &str, secondary_mode: KeyboardViewMode) -> Vec<KeyCap> {
    let y = 6.0;
    let h = 28.0;
    let gap = 4.0;
    let mut x = 368.0;

    let items = [
        (
            "mode_compact",
            "Compact",
            84.0,
            KeyAction::SwitchMode(KeyboardViewMode::CompactRescue),
            KeyAccent::Normal,
        ),
        (
            secondary_mode_id,
            secondary_label,
            64.0,
            KeyAction::SwitchMode(secondary_mode),
            KeyAccent::Normal,
        ),
        ("mic", "Mic", 68.0, KeyAction::ToggleDictation, KeyAccent::Primary),
        ("close", "Close", 64.0, KeyAction::CloseKeyboard, KeyAccent::Danger),
    ];

    let mut keys = Vec::with_capacity(items.len());
    for (id, label, w, action, accent) in items {
        keys.push(make_key(id, label, x, y, w, h, action, accent, false, false));
        x += w + gap;
    }
    keys
}

fn letter_label(ch: char, upper: bool) -> String {
    if upper {
        ch.to_ascii_uppercase().to_string()
    } else {
        ch.to_string()
    }
}

fn build_full_qwerty(shift: bool, caps: bool, ctrl: bool, alt: bool) -> Vec<KeyCap> {
    let mut keys = build_header("mode_symbols", "123", KeyboardViewMode::Symbols);
    let upper = shift || caps;
    let gap = 4.0;
    let row_h = 44.0;

    // Row 1: q w e r t y u i o p ⌫ (y = 38.0)
    let row1: [(&'static str, char); 10] = [
        ("key_q", 'q'),
        ("key_w", 'w'),
        ("key_e", 'e'),
        ("key_r", 'r'),
        ("key_t", 't'),
        ("key_y", 'y'),
        ("key_u", 'u'),
        ("key_i", 'i'),
        ("key_o", 'o'),
        ("key_p", 'p'),
    ];
    let mut x = 8.0;
    let y1 = 38.0;
    for (id, ch) in row1 {
        keys.push(make_key(
            id,
            letter_label(ch, upper),
            x,
            y1,
            52.0,
            row_h,
            KeyAction::Unicode(ch),
            KeyAccent::Normal,
            false,
            false,
        ));
        x += 52.0 + gap;
    }
    keys.push(make_key(
        "backspace",
        "⌫",
        x,
        y1,
        92.0,
        row_h,
        KeyAction::VirtualKey(VK_BACK),
        KeyAccent::Modifier,
        false,
        true,
    ));

    // Row 2: a s d f g h j k l ↵ (y = 86.0)
    let row2: [(&'static str, char); 9] = [
        ("key_a", 'a'),
        ("key_s", 's'),
        ("key_d", 'd'),
        ("key_f", 'f'),
        ("key_g", 'g'),
        ("key_h", 'h'),
        ("key_j", 'j'),
        ("key_k", 'k'),
        ("key_l", 'l'),
    ];
    x = 22.0;
    let y2 = 86.0;
    for (id, ch) in row2 {
        keys.push(make_key(
            id,
            letter_label(ch, upper),
            x,
            y2,
            54.0,
            row_h,
            KeyAction::Unicode(ch),
            KeyAccent::Normal,
            false,
            false,
        ));
        x += 54.0 + gap;
    }
    keys.push(make_key(
        "enter",
        "↵",
        x,
        y2,
        116.0,
        row_h,
        KeyAction::VirtualKey(VK_RETURN),
        KeyAccent::Accent,
        false,
        false,
    ));

    // Row 3: ⇧ z x c v b n m , . ⇧ (y = 134.0)
    let y3 = 134.0;
    let shift_label = if caps { "⇪" } else { "⇧" };
    let shift_active = shift || caps;
    x = 8.0;
    keys.push(make_key(
        "shift_left",
        shift_label,
        x,
        y3,
        74.0,
        row_h,
        KeyAction::ToggleShift,
        KeyAccent::Modifier,
        shift_active,
        false,
    ));
    x += 74.0 + gap;

    let row3: [(&'static str, char, bool); 9] = [
        ("key_z", 'z', true),
        ("key_x", 'x', true),
        ("key_c", 'c', true),
        ("key_v", 'v', true),
        ("key_b", 'b', true),
        ("key_n", 'n', true),
        ("key_m", 'm', true),
        ("key_comma", ',', false),
        ("key_period", '.', false),
    ];
    for (id, ch, is_alpha) in row3 {
        let lbl = if is_alpha {
            letter_label(ch, upper)
        } else {
            ch.to_string()
        };
        keys.push(make_key(
            id,
            lbl,
            x,
            y3,
            51.0,
            row_h,
            KeyAction::Unicode(ch),
            KeyAccent::Normal,
            false,
            false,
        ));
        x += 51.0 + gap;
    }
    keys.push(make_key(
        "shift_right",
        shift_label,
        x,
        y3,
        79.0,
        row_h,
        KeyAction::ToggleShift,
        KeyAccent::Modifier,
        shift_active,
        false,
    ));

    // Row 4: Ctrl, Alt, Space, ←, ↑, ↓, →, W⌫, ⇥ (y = 182.0)
    let y4 = 182.0;
    x = 8.0;
    let row4: [(&'static str, &str, f32, KeyAction, KeyAccent, bool, bool); 9] = [
        ("ctrl", "Ctrl", 54.0, KeyAction::ToggleCtrl, KeyAccent::Modifier, ctrl, false),
        ("alt", "Alt", 50.0, KeyAction::ToggleAlt, KeyAccent::Modifier, alt, false),
        (
            "space",
            "SPACE",
            242.0,
            KeyAction::VirtualKey(VK_SPACE),
            KeyAccent::SpaceRescue,
            false,
            true,
        ),
        (
            "left",
            "←",
            40.0,
            KeyAction::VirtualKey(VK_LEFT),
            KeyAccent::Normal,
            false,
            true,
        ),
        (
            "up",
            "↑",
            40.0,
            KeyAction::VirtualKey(VK_UP),
            KeyAccent::Normal,
            false,
            true,
        ),
        (
            "down",
            "↓",
            40.0,
            KeyAction::VirtualKey(VK_DOWN),
            KeyAccent::Normal,
            false,
            true,
        ),
        (
            "right",
            "→",
            40.0,
            KeyAction::VirtualKey(VK_RIGHT),
            KeyAccent::Normal,
            false,
            true,
        ),
        (
            "word_backspace",
            "W⌫",
            60.0,
            KeyAction::Chord {
                modifiers: vec![VK_CONTROL],
                vk: VK_BACK,
            },
            KeyAccent::Modifier,
            false,
            false,
        ),
        (
            "tab",
            "⇥",
            54.0,
            KeyAction::VirtualKey(VK_TAB),
            KeyAccent::Modifier,
            false,
            false,
        ),
    ];
    for (id, label, w, action, accent, active, repeatable) in row4 {
        keys.push(make_key(id, label, x, y4, w, row_h, action, accent, active, repeatable));
        x += w + gap;
    }

    keys
}

fn build_symbols() -> Vec<KeyCap> {
    let mut keys = build_header("mode_qwerty", "ABC", KeyboardViewMode::FullQwerty);
    let gap = 4.0;
    let row_h = 44.0;

    // Row 1: 1 2 3 4 5 6 7 8 9 0 ⌫ (y = 38.0)
    let row1: [(&'static str, char); 10] = [
        ("sym_1", '1'),
        ("sym_2", '2'),
        ("sym_3", '3'),
        ("sym_4", '4'),
        ("sym_5", '5'),
        ("sym_6", '6'),
        ("sym_7", '7'),
        ("sym_8", '8'),
        ("sym_9", '9'),
        ("sym_0", '0'),
    ];
    let mut x = 8.0;
    let y1 = 38.0;
    for (id, ch) in row1 {
        keys.push(make_key(
            id,
            ch.to_string(),
            x,
            y1,
            52.0,
            row_h,
            KeyAction::Unicode(ch),
            KeyAccent::Normal,
            false,
            false,
        ));
        x += 52.0 + gap;
    }
    keys.push(make_key(
        "backspace",
        "⌫",
        x,
        y1,
        92.0,
        row_h,
        KeyAction::VirtualKey(VK_BACK),
        KeyAccent::Modifier,
        false,
        true,
    ));

    // Row 2: - / : ; ( ) $ & @ " ↵ (y = 86.0)
    let row2: [(&'static str, char); 10] = [
        ("sym_dash", '-'),
        ("sym_slash", '/'),
        ("sym_colon", ':'),
        ("sym_semi", ';'),
        ("sym_lparen", '('),
        ("sym_rparen", ')'),
        ("sym_dollar", '$'),
        ("sym_amp", '&'),
        ("sym_at", '@'),
        ("sym_dquote", '"'),
    ];
    x = 8.0;
    let y2 = 86.0;
    for (id, ch) in row2 {
        keys.push(make_key(
            id,
            ch.to_string(),
            x,
            y2,
            52.0,
            row_h,
            KeyAction::Unicode(ch),
            KeyAccent::Normal,
            false,
            false,
        ));
        x += 52.0 + gap;
    }
    keys.push(make_key(
        "enter",
        "↵",
        x,
        y2,
        92.0,
        row_h,
        KeyAction::VirtualKey(VK_RETURN),
        KeyAccent::Accent,
        false,
        false,
    ));

    // Row 3: [ ] { } # % ^ * + = _ (y = 134.0)
    let row3: [(&'static str, char, f32); 11] = [
        ("sym_lbracket", '[', 56.0),
        ("sym_rbracket", ']', 56.0),
        ("sym_lbrace", '{', 56.0),
        ("sym_rbrace", '}', 56.0),
        ("sym_hash", '#', 56.0),
        ("sym_percent", '%', 56.0),
        ("sym_caret", '^', 56.0),
        ("sym_star", '*', 55.0),
        ("sym_plus", '+', 55.0),
        ("sym_eq", '=', 55.0),
        ("sym_under", '_', 55.0),
    ];
    x = 8.0;
    let y3 = 134.0;
    for (id, ch, w) in row3 {
        keys.push(make_key(
            id,
            ch.to_string(),
            x,
            y3,
            w,
            row_h,
            KeyAction::Unicode(ch),
            KeyAccent::Normal,
            false,
            false,
        ));
        x += w + gap;
    }

    // Row 4: \ | ~ < > , . ? ! ' Space (y = 182.0)
    let row4: [(&'static str, char); 10] = [
        ("sym_bslash", '\\'),
        ("sym_pipe", '|'),
        ("sym_tilde", '~'),
        ("sym_lt", '<'),
        ("sym_gt", '>'),
        ("sym_comma", ','),
        ("sym_period", '.'),
        ("sym_question", '?'),
        ("sym_bang", '!'),
        ("sym_squote", '\''),
    ];
    x = 8.0;
    let y4 = 182.0;
    for (id, ch) in row4 {
        keys.push(make_key(
            id,
            ch.to_string(),
            x,
            y4,
            48.0,
            row_h,
            KeyAction::Unicode(ch),
            KeyAccent::Normal,
            false,
            false,
        ));
        x += 48.0 + gap;
    }
    keys.push(make_key(
        "space",
        "SPACE",
        x,
        y4,
        132.0,
        row_h,
        KeyAction::VirtualKey(VK_SPACE),
        KeyAccent::SpaceRescue,
        false,
        true,
    ));

    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rects_overlap(a: &KeyCap, b: &KeyCap) -> bool {
        a.x < b.x + b.w && a.x + a.w > b.x && a.y < b.y + b.h && a.y + a.h > b.y
    }

    fn assert_layout_valid(mode: KeyboardViewMode) {
        let model = FloatingKeyboardModel::new(mode);
        let (width, height) = model.dimensions();
        let keys = model.keys();
        assert!(!keys.is_empty());

        for (i, k) in keys.iter().enumerate() {
            assert!(k.w > 0.0 && k.h > 0.0, "key {} has non-positive size", k.id);
            assert!(
                k.x >= 0.0 && k.y >= 0.0 && k.x + k.w <= width && k.y + k.h <= height,
                "key {} ({}, {}, {}, {}) out of bounds ({}, {})",
                k.id,
                k.x,
                k.y,
                k.w,
                k.h,
                width,
                height
            );
            for other in keys.iter().skip(i + 1) {
                assert!(
                    !rects_overlap(k, other),
                    "overlap in {:?} between {} and {}",
                    mode,
                    k.id,
                    other.id
                );
            }
            // Center of every key must hit-test back to that key index.
            let cx = k.x + k.w * 0.5;
            let cy = k.y + k.h * 0.5;
            assert_eq!(model.hit_test(cx, cy), Some(i), "hit_test failed for {}", k.id);
        }
    }

    fn find_key_index(model: &FloatingKeyboardModel, id: &str) -> usize {
        model
            .keys()
            .iter()
            .position(|k| k.id == id)
            .unwrap_or_else(|| panic!("missing key id {id}"))
    }

    #[test]
    fn all_three_layouts_have_zero_overlaps_and_fit_bounds() {
        assert_layout_valid(KeyboardViewMode::CompactRescue);
        assert_layout_valid(KeyboardViewMode::FullQwerty);
        assert_layout_valid(KeyboardViewMode::Symbols);
    }

    #[test]
    fn dimensions_match_spec() {
        let mut model = FloatingKeyboardModel::new(KeyboardViewMode::CompactRescue);
        assert_eq!(model.dimensions(), (364.0, 58.0));

        model.set_mode(KeyboardViewMode::FullQwerty);
        assert_eq!(model.mode(), KeyboardViewMode::FullQwerty);
        assert_eq!(model.dimensions(), (668.0, 232.0));

        model.set_mode(KeyboardViewMode::Symbols);
        assert_eq!(model.mode(), KeyboardViewMode::Symbols);
        assert_eq!(model.dimensions(), (668.0, 232.0));
    }

    #[test]
    fn hit_test_miss_outside_keys_and_invalid_press() {
        let mut model = FloatingKeyboardModel::new(KeyboardViewMode::CompactRescue);
        assert_eq!(model.hit_test(-1.0, 10.0), None);
        assert_eq!(model.hit_test(1.0, 10.0), None);
        assert_eq!(model.hit_test(500.0, 10.0), None);
        assert!(model.press_key(999).is_empty());
    }

    #[test]
    fn sticky_shift_caps_lock_and_auto_release() {
        let mut model = FloatingKeyboardModel::new(KeyboardViewMode::FullQwerty);
        let shift_idx = find_key_index(&model, "shift_left");
        let a_idx = find_key_index(&model, "key_a");
        let b_idx = find_key_index(&model, "key_b");

        // Single tap Shift -> one-shot active, next key uppercased & auto-released
        assert!(model.press_key(shift_idx).is_empty());
        assert!(model.shift_active());
        assert!(!model.caps_active());
        assert_eq!(model.keys()[a_idx].label, "A");
        assert!(model.keys()[shift_idx].active);

        assert_eq!(model.press_key(a_idx), vec![KeyAction::Unicode('A')]);
        assert!(!model.shift_active());
        assert!(!model.caps_active());
        assert_eq!(model.keys()[a_idx].label, "a");

        // Double tap Shift -> Caps lock active, stays on across multiple presses
        assert!(model.press_key(shift_idx).is_empty());
        assert!(model.shift_active());
        assert!(model.press_key(shift_idx).is_empty());
        assert!(!model.shift_active());
        assert!(model.caps_active());

        assert_eq!(model.press_key(a_idx), vec![KeyAction::Unicode('A')]);
        assert_eq!(model.press_key(b_idx), vec![KeyAction::Unicode('B')]);
        assert!(model.caps_active());

        // Tap Shift again -> turns off Caps lock
        assert!(model.press_key(shift_idx).is_empty());
        assert!(!model.caps_active());
        assert_eq!(model.press_key(a_idx), vec![KeyAction::Unicode('a')]);
    }

    #[test]
    fn sticky_ctrl_and_alt_emit_chords_and_auto_release() {
        let mut model = FloatingKeyboardModel::new(KeyboardViewMode::FullQwerty);
        let ctrl_idx = find_key_index(&model, "ctrl");
        let alt_idx = find_key_index(&model, "alt");
        let shift_idx = find_key_index(&model, "shift_right");
        let c_idx = find_key_index(&model, "key_c");
        let enter_idx = find_key_index(&model, "enter");

        // Ctrl+C -> Chord { modifiers: [0x11], vk: 0x43 }
        assert!(model.press_key(ctrl_idx).is_empty());
        assert!(model.ctrl_active());
        assert!(model.keys()[ctrl_idx].active);
        assert_eq!(
            model.press_key(c_idx),
            vec![KeyAction::Chord {
                modifiers: vec![0x11],
                vk: 0x43
            }]
        );
        assert!(!model.ctrl_active());

        // Ctrl+Alt+Shift+Enter
        model.press_key(ctrl_idx);
        model.press_key(alt_idx);
        model.press_key(shift_idx);
        assert!(model.ctrl_active() && model.alt_active() && model.shift_active());
        assert_eq!(
            model.press_key(enter_idx),
            vec![KeyAction::Chord {
                modifiers: vec![0x11, 0x12, 0x10],
                vk: 0x0D
            }]
        );
        assert!(!model.ctrl_active() && !model.alt_active() && !model.shift_active());
    }

    #[test]
    fn mode_switch_and_compact_rescue_actions() {
        let mut model = FloatingKeyboardModel::new(KeyboardViewMode::CompactRescue);
        let full_idx = find_key_index(&model, "mode_full");
        let actions = model.press_key(full_idx);
        assert_eq!(actions, vec![KeyAction::SwitchMode(KeyboardViewMode::FullQwerty)]);
        assert_eq!(model.mode(), KeyboardViewMode::FullQwerty);

        let sym_idx = find_key_index(&model, "mode_symbols");
        assert_eq!(
            model.press_key(sym_idx),
            vec![KeyAction::SwitchMode(KeyboardViewMode::Symbols)]
        );
        assert_eq!(model.mode(), KeyboardViewMode::Symbols);

        let compact_idx = find_key_index(&model, "mode_compact");
        assert_eq!(
            model.press_key(compact_idx),
            vec![KeyAction::SwitchMode(KeyboardViewMode::CompactRescue)]
        );

        let word_bksp_idx = find_key_index(&model, "word_backspace");
        assert_eq!(
            model.press_key(word_bksp_idx),
            vec![KeyAction::Chord {
                modifiers: vec![0x11],
                vk: VK_BACK
            }]
        );

        let paste_idx = find_key_index(&model, "paste");
        assert_eq!(
            model.press_key(paste_idx),
            vec![KeyAction::Chord {
                modifiers: vec![0x11],
                vk: 0x56
            }]
        );

        let mic_idx = find_key_index(&model, "mic");
        assert_eq!(model.press_key(mic_idx), vec![KeyAction::ToggleDictation]);

        let undo_idx = find_key_index(&model, "undo");
        assert_eq!(model.press_key(undo_idx), vec![KeyAction::UndoLast]);
    }

    #[test]
    fn repeatable_keys_configured_only_on_space_backspace_and_arrows() {
        let qwerty = FloatingKeyboardModel::new(KeyboardViewMode::FullQwerty);
        let repeatable_ids: Vec<&str> = qwerty
            .keys()
            .iter()
            .filter(|k| k.repeatable)
            .map(|k| k.id)
            .collect();
        assert_eq!(
            repeatable_ids,
            vec!["backspace", "space", "left", "up", "down", "right"]
        );

        let compact = FloatingKeyboardModel::new(KeyboardViewMode::CompactRescue);
        let compact_repeat: Vec<&str> = compact
            .keys()
            .iter()
            .filter(|k| k.repeatable)
            .map(|k| k.id)
            .collect();
        assert_eq!(compact_repeat, vec!["space", "backspace"]);
    }

    #[test]
    fn symbols_layout_contains_all_spec_digits_and_punctuation() {
        let mut model = FloatingKeyboardModel::new(KeyboardViewMode::Symbols);
        let expected_chars: Vec<char> = "1234567890-/:;()$&@\"[]{}#%^*+=_\\|~<>.,?!'"
            .chars()
            .collect();

        for ch in expected_chars {
            let idx = model
                .keys()
                .iter()
                .position(|k| k.action == KeyAction::Unicode(ch))
                .unwrap_or_else(|| panic!("missing symbol {ch:?}"));
            assert_eq!(model.press_key(idx), vec![KeyAction::Unicode(ch)]);
        }

        let qwerty_idx = find_key_index(&model, "mode_qwerty");
        assert_eq!(
            model.press_key(qwerty_idx),
            vec![KeyAction::SwitchMode(KeyboardViewMode::FullQwerty)]
        );
    }

    #[test]
    fn ctrl_and_alt_work_with_punctuation_and_virtual_keys() {
        let mut model = FloatingKeyboardModel::new(KeyboardViewMode::FullQwerty);
        let ctrl_idx = find_key_index(&model, "ctrl");
        let alt_idx = find_key_index(&model, "alt");
        let bksp_idx = find_key_index(&model, "backspace");
        let tab_idx = find_key_index(&model, "tab");
        let comma_idx = find_key_index(&model, "key_comma");

        model.press_key(ctrl_idx);
        assert_eq!(
            model.press_key(bksp_idx),
            vec![KeyAction::Chord {
                modifiers: vec![0x11],
                vk: VK_BACK
            }]
        );
        assert!(!model.ctrl_active());

        model.press_key(alt_idx);
        assert_eq!(
            model.press_key(tab_idx),
            vec![KeyAction::Chord {
                modifiers: vec![0x12],
                vk: 0x09
            }]
        );
        assert!(!model.alt_active());

        model.press_key(ctrl_idx);
        assert_eq!(
            model.press_key(comma_idx),
            vec![KeyAction::Chord {
                modifiers: vec![0x11],
                vk: 0xBC
            }]
        );
    }

    #[test]
    fn close_keyboard_and_non_alpha_with_shift() {
        let mut model = FloatingKeyboardModel::new(KeyboardViewMode::FullQwerty);
        let shift_idx = find_key_index(&model, "shift_left");
        let period_idx = find_key_index(&model, "key_period");
        let close_idx = find_key_index(&model, "close");

        model.press_key(shift_idx);
        assert!(model.shift_active());
        assert_eq!(model.press_key(period_idx), vec![KeyAction::Unicode('.')]);
        assert!(!model.shift_active());

        assert_eq!(model.press_key(close_idx), vec![KeyAction::CloseKeyboard]);
    }
}
