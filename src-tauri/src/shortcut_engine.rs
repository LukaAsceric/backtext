use crate::controller::{is_modifier_only_shortcut, is_valid_modifier_only_shortcut};
use std::collections::HashSet;
use std::str::FromStr;
use tauri_plugin_global_shortcut::{Shortcut, ShortcutState};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShortcutSlot {
    Hover,
    VoiceTyping,
    VoiceTypingContext,
}

impl ShortcutSlot {
    pub fn label_de(self) -> &'static str {
        match self {
            ShortcutSlot::Hover => "Hover-Assistent",
            ShortcutSlot::VoiceTyping => "Voice Typing",
            ShortcutSlot::VoiceTypingContext => "Kontext-Diktat",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PlannedSlotBinding {
    Carbon(Shortcut),
    Native(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShortcutBindingPlan {
    pub hover: PlannedSlotBinding,
    pub voice_typing: Option<PlannedSlotBinding>,
    pub voice_typing_context: Option<PlannedSlotBinding>,
}

impl ShortcutBindingPlan {
    pub fn hover_carbon(&self) -> Option<Shortcut> {
        match self.hover {
            PlannedSlotBinding::Carbon(sc) => Some(sc),
            PlannedSlotBinding::Native(_) => None,
        }
    }

    pub fn hover_native(&self) -> Option<&str> {
        match &self.hover {
            PlannedSlotBinding::Native(s) => Some(s.as_str()),
            PlannedSlotBinding::Carbon(_) => None,
        }
    }

    pub fn vt_carbon(&self) -> Option<Shortcut> {
        match self.voice_typing {
            Some(PlannedSlotBinding::Carbon(sc)) => Some(sc),
            _ => None,
        }
    }

    pub fn vt_native(&self) -> Option<&str> {
        match &self.voice_typing {
            Some(PlannedSlotBinding::Native(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    pub fn vt_ctx_carbon(&self) -> Option<Shortcut> {
        match self.voice_typing_context {
            Some(PlannedSlotBinding::Carbon(sc)) => Some(sc),
            _ => None,
        }
    }

    pub fn vt_ctx_native(&self) -> Option<&str> {
        match &self.voice_typing_context {
            Some(PlannedSlotBinding::Native(s)) => Some(s.as_str()),
            _ => None,
        }
    }
}

/// Normalizes key tokens emitted by `ShortcutTriggerPicker` into canonical tokens accepted by
/// `tauri_plugin_global_shortcut::Shortcut::from_str`.
pub fn normalize_carbon_shortcut_spec(spec: &str) -> String {
    let parts: Vec<String> = spec
        .split('+')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|tok| match tok {
            "Option" => "Alt".to_string(),
            "Cmd" | "Command" => "CommandOrControl".to_string(),
            "Ctrl" => "Control".to_string(),
            "Up" => "ArrowUp".to_string(),
            "Down" => "ArrowDown".to_string(),
            "Left" => "ArrowLeft".to_string(),
            "Right" => "ArrowRight".to_string(),
            "Return" => "Enter".to_string(),
            other => other.to_string(),
        })
        .collect();
    parts.join("+")
}

/// Parses a non-native global shortcut specification into a `tauri_plugin_global_shortcut::Shortcut`.
pub fn parse_carbon_shortcut(spec: &str) -> Result<Shortcut, String> {
    let normalized = normalize_carbon_shortcut_spec(spec);
    if normalized.is_empty() {
        return Err("Shortcut darf nicht leer sein.".to_string());
    }
    Shortcut::from_str(&normalized).map_err(|e| format!("Ungültiges Shortcut-Format '{spec}': {e}"))
}

fn canonical_mod_token_for_conflict(tok: &str) -> String {
    match tok.trim() {
        "Alt" | "Option" => "Option".to_string(),
        "CommandOrControl" | "Super" | "Cmd" | "Command" | "Meta" => "Command".to_string(),
        "Control" | "Ctrl" => "Control".to_string(),
        other => other.to_string(),
    }
}

fn canonical_key_token_for_conflict(tok: &str) -> String {
    match tok.trim() {
        "ArrowUp" | "Up" => "Up".to_string(),
        "ArrowDown" | "Down" => "Down".to_string(),
        "ArrowLeft" | "Left" => "Left".to_string(),
        "ArrowRight" | "Right" => "Right".to_string(),
        "Return" => "Enter".to_string(),
        other => other.to_ascii_uppercase(),
    }
}

/// Computes a canonical comparison key across Carbon & Native specs so aliases like
/// `Alt+Space` / `Option+Space` or `Modifier:Option+Fn` / `Modifier:Fn+Option` compare equal.
pub fn canonical_conflict_key(spec: &str) -> Option<String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("none") {
        return None;
    }
    if let Some(rest) = trimmed.strip_prefix("DoubleTap:") {
        return Some(format!(
            "DoubleTap:{}",
            canonical_mod_token_for_conflict(rest)
        ));
    }
    if let Some(rest) = trimmed.strip_prefix("Modifier:") {
        let mut mods: Vec<String> = rest
            .split('+')
            .map(str::trim)
            .filter(|t| !t.is_empty())
            .map(canonical_mod_token_for_conflict)
            .collect();
        mods.sort();
        mods.dedup();
        if mods.is_empty() {
            return None;
        }
        return Some(format!("Modifier:{}", mods.join("+")));
    }
    let parts: Vec<&str> = trimmed
        .split('+')
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    if parts.len() == 1 {
        return Some(format!(
            "Key:{}",
            canonical_key_token_for_conflict(parts[0])
        ));
    }
    let (key, mods_slice) = parts.split_last()?;
    let mut mods: Vec<String> = mods_slice
        .iter()
        .map(|m| canonical_mod_token_for_conflict(m))
        .collect();
    mods.sort();
    mods.dedup();
    Some(format!(
        "Combo:{}+{}",
        mods.join("+"),
        canonical_key_token_for_conflict(key)
    ))
}

fn validate_and_build_binding(
    spec: &str,
    slot: ShortcutSlot,
) -> Result<PlannedSlotBinding, String> {
    let trimmed = spec.trim();
    if trimmed.is_empty() {
        return Err(format!(
            "Shortcut für {} darf nicht leer sein.",
            slot.label_de()
        ));
    }
    if is_modifier_only_shortcut(trimmed) {
        if !is_valid_modifier_only_shortcut(trimmed) {
            return Err(format!(
                "Ungültiger Shortcut '{}' für {}.",
                trimmed,
                slot.label_de()
            ));
        }
        Ok(PlannedSlotBinding::Native(trimmed.to_string()))
    } else {
        let sc = parse_carbon_shortcut(trimmed)?;
        Ok(PlannedSlotBinding::Carbon(sc))
    }
}

/// Validates and routes all three shortcut slots (`Hover`, `VoiceTyping`, `VoiceTypingContext`)
/// into Carbon vs Native `CGEventTap` bindings while rejecting cross-slot duplicates.
pub fn plan_shortcut_bindings(
    hover_spec: &str,
    vt_spec: &str,
    vt_ctx_spec: &str,
    vt_enabled: bool,
) -> Result<ShortcutBindingPlan, String> {
    let hover = validate_and_build_binding(hover_spec, ShortcutSlot::Hover)?;
    let mut used_keys: Vec<(String, ShortcutSlot)> = Vec::new();
    if let Some(key) = canonical_conflict_key(hover_spec) {
        used_keys.push((key, ShortcutSlot::Hover));
    }

    let voice_typing = if vt_enabled && !vt_spec.trim().is_empty() {
        let binding = validate_and_build_binding(vt_spec, ShortcutSlot::VoiceTyping)?;
        if let Some(key) = canonical_conflict_key(vt_spec) {
            if let Some((_, existing_slot)) = used_keys.iter().find(|(k, _)| *k == key) {
                return Err(format!(
                    "Dieser Shortcut ist bereits für {} belegt.",
                    existing_slot.label_de()
                ));
            }
            used_keys.push((key, ShortcutSlot::VoiceTyping));
        }
        Some(binding)
    } else {
        None
    };

    let voice_typing_context = if vt_enabled && !vt_ctx_spec.trim().is_empty() {
        let binding = validate_and_build_binding(vt_ctx_spec, ShortcutSlot::VoiceTypingContext)?;
        if let Some(key) = canonical_conflict_key(vt_ctx_spec) {
            if let Some((_, existing_slot)) = used_keys.iter().find(|(k, _)| *k == key) {
                return Err(format!(
                    "Dieser Shortcut ist bereits für {} belegt.",
                    existing_slot.label_de()
                ));
            }
        }
        Some(binding)
    } else {
        None
    };

    Ok(ShortcutBindingPlan {
        hover,
        voice_typing,
        voice_typing_context,
    })
}

/// Checks a shortcut of the live answer help. These only support key combinations: the native
/// modifier watcher belongs to dictation. `taken` holds `(spec, name)` of everything else in use.
pub fn plan_live_assist_shortcut(
    spec: &str,
    taken: &[(&str, &str)],
) -> Result<Option<Shortcut>, String> {
    if spec.trim().is_empty() {
        return Ok(None);
    }
    let shortcut = parse_carbon_shortcut(spec).map_err(|_| {
        "Bitte eine Kombination aus Zusatztaste und Taste wählen, zum Beispiel ⌥⇧Leertaste."
            .to_string()
    })?;
    if shortcut.mods.is_empty() {
        return Err("Bitte mindestens eine Zusatztaste wie ⌥ oder ⌘ verwenden.".into());
    }
    let key = canonical_conflict_key(spec);
    if let Some((_, name)) = taken
        .iter()
        .find(|(other, _)| key.is_some() && canonical_conflict_key(other) == key)
    {
        return Err(format!("Dieser Shortcut ist bereits für {name} belegt."));
    }
    Ok(Some(shortcut))
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CarbonShortcutAction {
    ToggleHover,
    StartVoiceHold { with_screen_context: bool },
    FinishVoiceHold,
    ToggleVoice { with_screen_context: bool },
    FinishDictationEnter,
    CancelDictationEscape,
    Ignore,
}

/// Pure routing function for `tauri_plugin_global_shortcut` events.
/// Guarantees unrecognized/stale shortcuts return `Ignore` instead of accidentally toggling Hover.
pub fn resolve_carbon_shortcut_action(
    is_hover: bool,
    is_vt: bool,
    is_vt_ctx: bool,
    is_dict_enter: bool,
    is_dict_escape: bool,
    vt_is_hold: bool,
    state: ShortcutState,
) -> CarbonShortcutAction {
    if state == ShortcutState::Released {
        if (is_vt || is_vt_ctx) && vt_is_hold {
            return CarbonShortcutAction::FinishVoiceHold;
        }
        return CarbonShortcutAction::Ignore;
    }
    if state != ShortcutState::Pressed {
        return CarbonShortcutAction::Ignore;
    }
    if is_dict_enter {
        return CarbonShortcutAction::FinishDictationEnter;
    }
    if is_dict_escape {
        return CarbonShortcutAction::CancelDictationEscape;
    }
    if is_vt || is_vt_ctx {
        let with_screen_context = is_vt_ctx;
        if vt_is_hold {
            return CarbonShortcutAction::StartVoiceHold {
                with_screen_context,
            };
        }
        return CarbonShortcutAction::ToggleVoice {
            with_screen_context,
        };
    }
    if is_hover {
        return CarbonShortcutAction::ToggleHover;
    }
    CarbonShortcutAction::Ignore
}

// ============================================================================
// Deterministic Native macOS Hotkey Watcher State Machine
// Exact mirror of `macos-sensor/Sources/main.swift` (`ModifierTriggerSlot` &
// `ModifierHotkeyWatcher`) with explicit monotonic `now_secs: f64` timestamps
// for zero-flakiness unit testing across all keys, modes, sleep/wake & races.
// ============================================================================

pub const VK_ESCAPE: u16 = 53;
pub const VK_RIGHT_COMMAND: u16 = 54;
pub const VK_LEFT_COMMAND: u16 = 55;
pub const VK_LEFT_SHIFT: u16 = 56;
pub const VK_LEFT_OPTION: u16 = 58;
pub const VK_LEFT_CONTROL: u16 = 59;
pub const VK_RIGHT_SHIFT: u16 = 60;
pub const VK_RIGHT_OPTION: u16 = 61;
pub const VK_RIGHT_CONTROL: u16 = 62;
pub const VK_FUNCTION: u16 = 63;

pub const MASK_SHIFT: u64 = 0x0002_0000;
pub const MASK_CONTROL: u64 = 0x0004_0000;
pub const MASK_OPTION: u64 = 0x0008_0000;
pub const MASK_COMMAND: u64 = 0x0010_0000;
pub const MASK_SECONDARY_FN: u64 = 0x0080_0000;

pub const DEVICE_LCTL_MASK: u64 = 0x0000_0001;
pub const DEVICE_LSHIFT_MASK: u64 = 0x0000_0002;
pub const DEVICE_RSHIFT_MASK: u64 = 0x0000_0004;
pub const DEVICE_LCMD_MASK: u64 = 0x0000_0008;
pub const DEVICE_RCMD_MASK: u64 = 0x0000_0010;
pub const DEVICE_LOPT_MASK: u64 = 0x0000_0020;
pub const DEVICE_ROPT_MASK: u64 = 0x0000_0040;
pub const DEVICE_RCTL_MASK: u64 = 0x0000_2000;

pub mod phys_mod {
    pub const FN: u16 = 1 << 0;
    pub const LEFT_CONTROL: u16 = 1 << 1;
    pub const RIGHT_CONTROL: u16 = 1 << 2;
    pub const LEFT_OPTION: u16 = 1 << 3;
    pub const RIGHT_OPTION: u16 = 1 << 4;
    pub const LEFT_SHIFT: u16 = 1 << 5;
    pub const RIGHT_SHIFT: u16 = 1 << 6;
    pub const LEFT_COMMAND: u16 = 1 << 7;
    pub const RIGHT_COMMAND: u16 = 1 << 8;

    pub const ANY_CONTROL: u16 = LEFT_CONTROL | RIGHT_CONTROL;
    pub const ANY_OPTION: u16 = LEFT_OPTION | RIGHT_OPTION;
    pub const ANY_SHIFT: u16 = LEFT_SHIFT | RIGHT_SHIFT;
    pub const ANY_COMMAND: u16 = LEFT_COMMAND | RIGHT_COMMAND;
}

pub fn is_spurious_fn_keycode(vk: u16) -> bool {
    matches!(
        vk,
        122 | 120
            | 99
            | 118
            | 96
            | 97
            | 98
            | 100
            | 101
            | 109
            | 103
            | 111
            | 105
            | 107
            | 113
            | 106
            | 64
            | 79
            | 80
            | 90
            | 115
            | 116
            | 117
            | 119
            | 121
            | 123
            | 124
            | 125
            | 126
    )
}

pub fn key_token_to_cg_keycode(token: &str) -> Option<u16> {
    match token.trim() {
        "A" => Some(0),
        "S" => Some(1),
        "D" => Some(2),
        "F" => Some(3),
        "H" => Some(4),
        "G" => Some(5),
        "Z" => Some(6),
        "X" => Some(7),
        "C" => Some(8),
        "V" => Some(9),
        "B" => Some(11),
        "Q" => Some(12),
        "W" => Some(13),
        "E" => Some(14),
        "R" => Some(15),
        "Y" => Some(16),
        "T" => Some(17),
        "1" => Some(18),
        "2" => Some(19),
        "3" => Some(20),
        "4" => Some(21),
        "6" => Some(22),
        "5" => Some(23),
        "Equal" => Some(24),
        "9" => Some(25),
        "7" => Some(26),
        "Minus" => Some(27),
        "8" => Some(28),
        "0" => Some(29),
        "BracketRight" => Some(30),
        "O" => Some(31),
        "U" => Some(32),
        "BracketLeft" => Some(33),
        "I" => Some(34),
        "P" => Some(35),
        "Enter" => Some(36),
        "L" => Some(37),
        "J" => Some(38),
        "Quote" => Some(39),
        "K" => Some(40),
        "Semicolon" => Some(41),
        "Backslash" => Some(42),
        "Comma" => Some(43),
        "Slash" => Some(44),
        "N" => Some(45),
        "M" => Some(46),
        "Period" => Some(47),
        "Tab" => Some(48),
        "Space" => Some(49),
        "Backquote" => Some(50),
        "Backspace" => Some(51),
        "Escape" => Some(53),
        "F17" => Some(64),
        "F18" => Some(79),
        "F19" => Some(80),
        "F20" => Some(90),
        "F5" => Some(96),
        "F6" => Some(97),
        "F7" => Some(98),
        "F3" => Some(99),
        "F8" => Some(100),
        "F9" => Some(101),
        "F11" => Some(103),
        "F13" => Some(105),
        "F16" => Some(106),
        "F14" => Some(107),
        "F10" => Some(109),
        "F12" => Some(111),
        "F15" => Some(113),
        "Home" => Some(115),
        "PageUp" => Some(116),
        "Delete" => Some(117),
        "F4" => Some(118),
        "End" => Some(119),
        "F2" => Some(120),
        "PageDown" => Some(121),
        "F1" => Some(122),
        "Left" | "ArrowLeft" => Some(123),
        "Right" | "ArrowRight" => Some(124),
        "Down" | "ArrowDown" => Some(125),
        "Up" | "ArrowUp" => Some(126),
        _ => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ModRequirement {
    pub accepted: u16,
}

impl ModRequirement {
    pub fn is_satisfied(self, active: u16) -> bool {
        (active & self.accepted) != 0
    }

    pub fn parse(token: &str) -> Option<Self> {
        let accepted = match token.trim() {
            "Fn" => phys_mod::FN,
            "Option" | "Alt" => phys_mod::ANY_OPTION,
            "LeftOption" => phys_mod::LEFT_OPTION,
            "RightOption" => phys_mod::RIGHT_OPTION,
            "Command" | "Super" | "Cmd" | "CommandOrControl" => phys_mod::ANY_COMMAND,
            "LeftCommand" => phys_mod::LEFT_COMMAND,
            "RightCommand" => phys_mod::RIGHT_COMMAND,
            "Control" | "Ctrl" => phys_mod::ANY_CONTROL,
            "LeftControl" => phys_mod::LEFT_CONTROL,
            "RightControl" => phys_mod::RIGHT_CONTROL,
            "Shift" => phys_mod::ANY_SHIFT,
            "LeftShift" => phys_mod::LEFT_SHIFT,
            "RightShift" => phys_mod::RIGHT_SHIFT,
            _ => return None,
        };
        Some(Self { accepted })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
pub struct ModifierSnapshot {
    pub fn_key: bool,
    pub option: bool,
    pub command: bool,
    pub control: bool,
    pub shift: bool,
    pub left_option: bool,
    pub right_option: bool,
    pub left_command: bool,
    pub right_command: bool,
    pub left_control: bool,
    pub right_control: bool,
    pub left_shift: bool,
    pub right_shift: bool,
}

/// Resolves a single modifier family `(any, left, right)` from `CGEventSourceFlagsState` bits,
/// lazily consulting `CGEventSourceKeyState` only when the family flag is active and neither
/// device-dependent side bit (`NX_DEVICEL*` / `NX_DEVICER*`) is set.
///
/// On macOS, the legacy base virtual keycodes (`kVK_Command` = 55, `kVK_Shift` = 56,
/// `kVK_Option` = 58, `kVK_Control` = 59) can report `true` alongside the right-side keycode
/// when only the right modifier is pressed, so OR-ing `keyState` unconditionally turns a single
/// right-side press into both sides (`Left* + Right*`).
pub fn resolve_polled_modifier_family(
    family_mask_set: bool,
    dev_left: bool,
    dev_right: bool,
    vk_left: u16,
    vk_right: u16,
    key_down: &mut impl FnMut(u16) -> bool,
) -> (bool, bool, bool) {
    if !family_mask_set {
        return (false, false, false);
    }
    if dev_left || dev_right {
        return (true, dev_left, dev_right);
    }
    if key_down(vk_right) {
        (true, false, true)
    } else if key_down(vk_left) {
        (true, true, false)
    } else {
        (true, false, false)
    }
}

/// Builds the serializable `ModifierSnapshot` payload emitted during macOS shortcut recording.
pub fn build_modifier_snapshot(
    flags: u64,
    mut key_down: impl FnMut(u16) -> bool,
) -> ModifierSnapshot {
    let fn_key = ((flags & MASK_SECONDARY_FN) != 0) || key_down(VK_FUNCTION);
    let (option, left_option, right_option) = resolve_polled_modifier_family(
        (flags & MASK_OPTION) != 0,
        (flags & DEVICE_LOPT_MASK) != 0,
        (flags & DEVICE_ROPT_MASK) != 0,
        VK_LEFT_OPTION,
        VK_RIGHT_OPTION,
        &mut key_down,
    );
    let (command, left_command, right_command) = resolve_polled_modifier_family(
        (flags & MASK_COMMAND) != 0,
        (flags & DEVICE_LCMD_MASK) != 0,
        (flags & DEVICE_RCMD_MASK) != 0,
        VK_LEFT_COMMAND,
        VK_RIGHT_COMMAND,
        &mut key_down,
    );
    let (control, left_control, right_control) = resolve_polled_modifier_family(
        (flags & MASK_CONTROL) != 0,
        (flags & DEVICE_LCTL_MASK) != 0,
        (flags & DEVICE_RCTL_MASK) != 0,
        VK_LEFT_CONTROL,
        VK_RIGHT_CONTROL,
        &mut key_down,
    );
    let (shift, left_shift, right_shift) = resolve_polled_modifier_family(
        (flags & MASK_SHIFT) != 0,
        (flags & DEVICE_LSHIFT_MASK) != 0,
        (flags & DEVICE_RSHIFT_MASK) != 0,
        VK_LEFT_SHIFT,
        VK_RIGHT_SHIFT,
        &mut key_down,
    );

    ModifierSnapshot {
        fn_key,
        option,
        command,
        control,
        shift,
        left_option,
        right_option,
        left_command,
        right_command,
        left_control,
        right_control,
        left_shift,
        right_shift,
    }
}

fn resolve_fallback_modifier_side(
    event_keycode: Option<u16>,
    is_flags_changed: bool,
    vk_left: u16,
    vk_right: u16,
    left_bit: u16,
    right_bit: u16,
    key_state: &mut impl FnMut(u16) -> bool,
) -> u16 {
    if is_flags_changed && event_keycode == Some(vk_right) {
        right_bit
    } else if is_flags_changed && event_keycode == Some(vk_left) {
        left_bit
    } else if key_state(vk_right) {
        right_bit
    } else {
        left_bit
    }
}

pub fn extract_phys_mods(
    raw_flags: u64,
    event_keycode: Option<u16>,
    is_flags_changed: bool,
    tracked_fn_down: &mut bool,
) -> u16 {
    extract_phys_mods_with_key_state(
        raw_flags,
        event_keycode,
        is_flags_changed,
        tracked_fn_down,
        |_| false,
    )
}

pub fn extract_phys_mods_with_key_state(
    raw_flags: u64,
    event_keycode: Option<u16>,
    is_flags_changed: bool,
    tracked_fn_down: &mut bool,
    mut key_state: impl FnMut(u16) -> bool,
) -> u16 {
    let mut mods: u16 = 0;

    if is_flags_changed {
        let fn_now = (raw_flags & MASK_SECONDARY_FN) != 0;
        *tracked_fn_down = fn_now;
        if fn_now {
            mods |= phys_mod::FN;
        }
    } else {
        let is_spurious = event_keycode.map(is_spurious_fn_keycode).unwrap_or(false);
        if is_spurious {
            if *tracked_fn_down {
                mods |= phys_mod::FN;
            }
        } else if (raw_flags & MASK_SECONDARY_FN) != 0 {
            mods |= phys_mod::FN;
        }
    }

    // Control
    if (raw_flags & DEVICE_LCTL_MASK) != 0 {
        mods |= phys_mod::LEFT_CONTROL;
    }
    if (raw_flags & DEVICE_RCTL_MASK) != 0 {
        mods |= phys_mod::RIGHT_CONTROL;
    }
    if (raw_flags & MASK_CONTROL) != 0 && (mods & phys_mod::ANY_CONTROL) == 0 {
        mods |= resolve_fallback_modifier_side(
            event_keycode,
            is_flags_changed,
            VK_LEFT_CONTROL,
            VK_RIGHT_CONTROL,
            phys_mod::LEFT_CONTROL,
            phys_mod::RIGHT_CONTROL,
            &mut key_state,
        );
    }

    // Option
    if (raw_flags & DEVICE_LOPT_MASK) != 0 {
        mods |= phys_mod::LEFT_OPTION;
    }
    if (raw_flags & DEVICE_ROPT_MASK) != 0 {
        mods |= phys_mod::RIGHT_OPTION;
    }
    if (raw_flags & MASK_OPTION) != 0 && (mods & phys_mod::ANY_OPTION) == 0 {
        mods |= resolve_fallback_modifier_side(
            event_keycode,
            is_flags_changed,
            VK_LEFT_OPTION,
            VK_RIGHT_OPTION,
            phys_mod::LEFT_OPTION,
            phys_mod::RIGHT_OPTION,
            &mut key_state,
        );
    }

    // Shift
    if (raw_flags & DEVICE_LSHIFT_MASK) != 0 {
        mods |= phys_mod::LEFT_SHIFT;
    }
    if (raw_flags & DEVICE_RSHIFT_MASK) != 0 {
        mods |= phys_mod::RIGHT_SHIFT;
    }
    if (raw_flags & MASK_SHIFT) != 0 && (mods & phys_mod::ANY_SHIFT) == 0 {
        mods |= resolve_fallback_modifier_side(
            event_keycode,
            is_flags_changed,
            VK_LEFT_SHIFT,
            VK_RIGHT_SHIFT,
            phys_mod::LEFT_SHIFT,
            phys_mod::RIGHT_SHIFT,
            &mut key_state,
        );
    }

    // Command
    if (raw_flags & DEVICE_LCMD_MASK) != 0 {
        mods |= phys_mod::LEFT_COMMAND;
    }
    if (raw_flags & DEVICE_RCMD_MASK) != 0 {
        mods |= phys_mod::RIGHT_COMMAND;
    }
    if (raw_flags & MASK_COMMAND) != 0 && (mods & phys_mod::ANY_COMMAND) == 0 {
        mods |= resolve_fallback_modifier_side(
            event_keycode,
            is_flags_changed,
            VK_LEFT_COMMAND,
            VK_RIGHT_COMMAND,
            phys_mod::LEFT_COMMAND,
            phys_mod::RIGHT_COMMAND,
            &mut key_state,
        );
    }

    mods
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NativeTriggerKind {
    DoubleTap(ModRequirement),
    ModifierChord(Vec<ModRequirement>),
    KeyCombo(Vec<ModRequirement>, u16),
}

#[derive(Debug, Clone)]
pub struct ModifierSlotMachine {
    pub kind: NativeTriggerKind,
    pub action_prefix: String,
    pub is_hold_mode: bool,
    union_allowed: u16,
    is_down: bool,
    awaiting_full_release: bool,
    contaminated: bool,
    down_at: f64,
    last_clean_tap_release_at: f64,
    hold_active: bool,
    hold_started_at: f64,
    last_state_change_at: f64,
    pending_hold_fire_at: Option<f64>,
    consumed_key_down: bool,
}

impl ModifierSlotMachine {
    pub fn parse(spec: &str, action_prefix: &str, is_hold_mode: bool) -> Option<Self> {
        let trimmed = spec.trim();
        if trimmed.is_empty() || trimmed == "none" {
            return None;
        }
        let (kind, union_allowed) = if let Some(mod_part) = trimmed.strip_prefix("DoubleTap:") {
            let req = ModRequirement::parse(mod_part)?;
            (NativeTriggerKind::DoubleTap(req), req.accepted)
        } else if let Some(rest) = trimmed.strip_prefix("Modifier:") {
            let tokens: Vec<&str> = rest
                .split('+')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .collect();
            if tokens.is_empty() || tokens.len() > 5 {
                return None;
            }
            let mut reqs = Vec::with_capacity(tokens.len());
            let mut union = 0u16;
            for tok in tokens {
                let req = ModRequirement::parse(tok)?;
                union |= req.accepted;
                reqs.push(req);
            }
            (NativeTriggerKind::ModifierChord(reqs), union)
        } else {
            let parts: Vec<&str> = trimmed
                .split('+')
                .map(str::trim)
                .filter(|t| !t.is_empty())
                .collect();
            let last = *parts.last()?;
            let keycode = key_token_to_cg_keycode(last)?;
            let mut reqs = Vec::with_capacity(parts.len().saturating_sub(1));
            let mut union = 0u16;
            for tok in &parts[..parts.len() - 1] {
                let req = ModRequirement::parse(tok)?;
                union |= req.accepted;
                reqs.push(req);
            }
            (NativeTriggerKind::KeyCombo(reqs, keycode), union)
        };

        Some(Self {
            kind,
            action_prefix: action_prefix.to_string(),
            is_hold_mode,
            union_allowed,
            is_down: false,
            awaiting_full_release: false,
            contaminated: false,
            down_at: 0.0,
            last_clean_tap_release_at: 0.0,
            hold_active: false,
            hold_started_at: 0.0,
            last_state_change_at: 0.0,
            pending_hold_fire_at: None,
            consumed_key_down: false,
        })
    }

    pub fn is_key_combo(&self) -> bool {
        matches!(self.kind, NativeTriggerKind::KeyCombo(..))
    }

    pub fn modifier_requirement_count(&self) -> usize {
        match &self.kind {
            NativeTriggerKind::ModifierChord(reqs) => reqs.len(),
            NativeTriggerKind::DoubleTap(_) => 1,
            NativeTriggerKind::KeyCombo(reqs, _) => reqs.len(),
        }
    }

    pub fn is_chord_satisfied(&self, active_mods: u16) -> bool {
        match &self.kind {
            NativeTriggerKind::ModifierChord(reqs) => {
                let all_ok = reqs.iter().all(|r| r.is_satisfied(active_mods));
                let no_extra = (active_mods & !self.union_allowed) == 0;
                all_ok && no_extra
            }
            _ => false,
        }
    }

    pub fn suppress_pending_hold_for_superset(&mut self) {
        if matches!(self.kind, NativeTriggerKind::ModifierChord(_))
            && !self.hold_active
            && (self.is_down || self.pending_hold_fire_at.is_some())
        {
            self.contaminated = true;
            self.pending_hold_fire_at = None;
        }
    }

    pub fn on_key_down(
        &mut self,
        keycode: u16,
        active_mods: u16,
        is_auto_repeat: bool,
        now: f64,
        events: &mut Vec<String>,
    ) -> bool {
        match &self.kind {
            NativeTriggerKind::DoubleTap(req) => {
                if (self.is_down || req.is_satisfied(active_mods)) && !self.hold_active {
                    self.contaminated = true;
                    self.pending_hold_fire_at = None;
                    self.last_state_change_at = now;
                }
                self.last_clean_tap_release_at = 0.0;
                false
            }
            NativeTriggerKind::ModifierChord(_) => {
                if (self.is_down || (active_mods & self.union_allowed) != 0) && !self.hold_active {
                    self.contaminated = true;
                    self.pending_hold_fire_at = None;
                    self.last_state_change_at = now;
                }
                self.last_clean_tap_release_at = 0.0;
                false
            }
            NativeTriggerKind::KeyCombo(reqs, target_kc) => {
                if keycode != *target_kc {
                    return false;
                }
                if self.hold_active && (now - self.hold_started_at) > 180.0 {
                    self.hold_active = false;
                    self.consumed_key_down = false;
                }
                let mut effective_mods = active_mods;
                if is_spurious_fn_keycode(*target_kc) && (self.union_allowed & phys_mod::FN) == 0 {
                    effective_mods &= !phys_mod::FN;
                }
                let all_satisfied = reqs.iter().all(|r| r.is_satisfied(effective_mods));
                let has_unexpected = (effective_mods & !self.union_allowed) != 0;
                if !all_satisfied || has_unexpected {
                    return false;
                }
                if is_auto_repeat {
                    return true;
                }
                self.consumed_key_down = true;
                self.last_state_change_at = now;
                if self.is_hold_mode {
                    if !self.hold_active {
                        self.hold_active = true;
                        self.hold_started_at = now;
                        events.push(format!("{}_down", self.action_prefix));
                    }
                } else {
                    events.push(format!("{}_toggle", self.action_prefix));
                }
                true
            }
        }
    }

    pub fn on_key_up(&mut self, keycode: u16, now: f64, events: &mut Vec<String>) -> bool {
        let NativeTriggerKind::KeyCombo(_, target_kc) = self.kind else {
            return false;
        };
        if keycode != target_kc {
            return false;
        }
        let mut consumed = false;
        if self.hold_active {
            self.hold_active = false;
            self.last_state_change_at = now;
            events.push(format!("{}_up", self.action_prefix));
            consumed = true;
        }
        if self.consumed_key_down {
            self.consumed_key_down = false;
            consumed = true;
        }
        consumed
    }

    pub fn on_flags_changed(&mut self, active_mods: u16, now: f64, events: &mut Vec<String>) {
        match self.kind.clone() {
            NativeTriggerKind::KeyCombo(reqs, _) => {
                if self.hold_active
                    && !reqs.is_empty()
                    && !reqs.iter().all(|r| r.is_satisfied(active_mods))
                {
                    self.hold_active = false;
                    self.last_state_change_at = now;
                    events.push(format!("{}_up", self.action_prefix));
                }
            }
            NativeTriggerKind::DoubleTap(req) => {
                let target_down = req.is_satisfied(active_mods);
                let other_down = (active_mods & !req.accepted) != 0;

                if target_down && !self.is_down {
                    self.is_down = true;
                    self.down_at = now;
                    self.contaminated = other_down;
                    self.last_state_change_at = now;

                    if !self.contaminated
                        && self.is_hold_mode
                        && self.last_clean_tap_release_at > 0.0
                        && (self.down_at - self.last_clean_tap_release_at) <= 0.42
                    {
                        self.pending_hold_fire_at = Some(now + 0.09);
                    }
                } else if target_down && self.is_down {
                    if other_down && !self.hold_active {
                        self.contaminated = true;
                        self.pending_hold_fire_at = None;
                        self.last_clean_tap_release_at = 0.0;
                        self.last_state_change_at = now;
                    }
                } else if !target_down && self.is_down {
                    let duration = now - self.down_at;
                    self.pending_hold_fire_at = None;
                    self.is_down = false;

                    if self.hold_active {
                        self.hold_active = false;
                        events.push(format!("{}_up", self.action_prefix));
                    } else if !self.contaminated {
                        if duration <= 0.42 {
                            if self.last_clean_tap_release_at > 0.0
                                && (self.down_at - self.last_clean_tap_release_at) <= 0.42
                            {
                                self.last_clean_tap_release_at = 0.0;
                                if !self.is_hold_mode {
                                    events.push(format!("{}_toggle", self.action_prefix));
                                }
                            } else {
                                self.last_clean_tap_release_at = now;
                            }
                        } else {
                            self.last_clean_tap_release_at = 0.0;
                        }
                    } else {
                        self.last_clean_tap_release_at = 0.0;
                    }
                    self.contaminated = false;
                    self.last_state_change_at = now;
                }
            }
            NativeTriggerKind::ModifierChord(reqs) => {
                let all_satisfied = reqs.iter().all(|r| r.is_satisfied(active_mods));
                let has_relevant_down = (active_mods & self.union_allowed) != 0;
                let has_unexpected = (active_mods & !self.union_allowed) != 0;

                if active_mods == 0 {
                    self.pending_hold_fire_at = None;
                    if self.hold_active {
                        self.hold_active = false;
                        events.push(format!("{}_up", self.action_prefix));
                    } else if self.is_down
                        && !self.contaminated
                        && !self.is_hold_mode
                        && !self.awaiting_full_release
                    {
                        let duration = now - self.down_at;
                        if duration <= 1.20 {
                            events.push(format!("{}_toggle", self.action_prefix));
                        }
                    }
                    self.is_down = false;
                    self.awaiting_full_release = false;
                    self.contaminated = false;
                    self.last_state_change_at = 0.0;
                    return;
                }

                if !has_relevant_down && !self.hold_active {
                    self.is_down = false;
                    self.awaiting_full_release = false;
                    self.contaminated = false;
                }

                if has_unexpected {
                    if !self.hold_active && (self.is_down || has_relevant_down) {
                        self.contaminated = true;
                        self.pending_hold_fire_at = None;
                        self.last_state_change_at = now;
                    }
                    return;
                }

                if all_satisfied && !self.is_down && !self.awaiting_full_release {
                    self.is_down = true;
                    self.down_at = now;
                    self.last_state_change_at = now;
                    if !self.contaminated && self.is_hold_mode {
                        let delay = if reqs.len() >= 2 { 0.08 } else { 0.10 };
                        self.pending_hold_fire_at = Some(now + delay);
                    }
                } else if !all_satisfied && self.is_down {
                    let duration = now - self.down_at;
                    self.pending_hold_fire_at = None;
                    self.is_down = false;

                    if self.hold_active {
                        self.hold_active = false;
                        self.awaiting_full_release = true;
                        events.push(format!("{}_up", self.action_prefix));
                    } else if !self.contaminated
                        && !self.is_hold_mode
                        && !self.awaiting_full_release
                        && duration <= 1.20
                    {
                        self.awaiting_full_release = true;
                        events.push(format!("{}_toggle", self.action_prefix));
                    }
                    self.last_state_change_at = now;
                }
            }
        }
    }

    pub fn tick_timers(&mut self, now: f64, events: &mut Vec<String>) {
        if let Some(fire_at) = self.pending_hold_fire_at {
            if now + 1e-9 >= fire_at {
                self.pending_hold_fire_at = None;
                if self.is_down && !self.contaminated && !self.hold_active {
                    self.hold_active = true;
                    self.hold_started_at = now;
                    if matches!(self.kind, NativeTriggerKind::DoubleTap(_)) {
                        self.last_clean_tap_release_at = 0.0;
                    }
                    self.last_state_change_at = now;
                    events.push(format!("{}_down", self.action_prefix));
                }
            }
        }
    }

    pub fn cancel_active_hold(&mut self, now: f64) {
        self.pending_hold_fire_at = None;
        if self.hold_active {
            self.hold_active = false;
            self.awaiting_full_release = true;
        }
        if self.is_down {
            self.contaminated = true;
        }
        self.consumed_key_down = false;
        self.last_clean_tap_release_at = 0.0;
        self.last_state_change_at = now;
    }

    pub fn is_active_or_down(&self) -> bool {
        self.hold_active || self.is_down
    }

    pub fn reset_stuck_modifier_state(&mut self) {
        if self.hold_active {
            return;
        }
        self.pending_hold_fire_at = None;
        self.is_down = false;
        self.awaiting_full_release = false;
        self.contaminated = false;
        self.consumed_key_down = false;
        self.last_clean_tap_release_at = 0.0;
        self.last_state_change_at = 0.0;
    }

    pub fn recover_stale_hold_if_released(&mut self, now: f64, events: &mut Vec<String>) {
        if !matches!(
            self.kind,
            NativeTriggerKind::ModifierChord(_) | NativeTriggerKind::DoubleTap(_)
        ) {
            return;
        }
        if self.hold_active && (now - self.hold_started_at) >= 1.5 {
            self.hold_active = false;
            self.pending_hold_fire_at = None;
            self.is_down = false;
            self.awaiting_full_release = false;
            self.contaminated = false;
            self.consumed_key_down = false;
            self.last_clean_tap_release_at = 0.0;
            self.last_state_change_at = 0.0;
            events.push(format!("{}_up", self.action_prefix));
        }
    }

    pub fn has_stuck_state(&self, now: f64, min_stale_secs: f64) -> bool {
        if self.hold_active {
            return false;
        }
        let dirty = self.is_down
            || self.awaiting_full_release
            || self.contaminated
            || self.consumed_key_down
            || self.last_clean_tap_release_at > 0.0;
        dirty
            && self.last_state_change_at > 0.0
            && (now - self.last_state_change_at) >= min_stale_secs
    }
}

pub struct NativeHotkeyEngine {
    pub slots: Vec<ModifierSlotMachine>,
    pub dictation_active: bool,
    consumed_escape_key_down: bool,
    tracked_fn_down: bool,
}

impl NativeHotkeyEngine {
    pub fn new(slots: Vec<ModifierSlotMachine>) -> Self {
        Self {
            slots,
            dictation_active: false,
            consumed_escape_key_down: false,
            tracked_fn_down: false,
        }
    }

    pub fn set_dictation_active(&mut self, active: bool) {
        self.dictation_active = active;
    }

    pub fn cancel_dictation_slots(&mut self, now: f64) {
        self.dictation_active = false;
        for slot in &mut self.slots {
            if slot.action_prefix.starts_with("voice") {
                slot.cancel_active_hold(now);
            }
        }
    }

    pub fn reset_after_wake_or_unlock(&mut self, now: f64) -> Vec<String> {
        let mut events = Vec::new();
        self.tracked_fn_down = false;
        self.consumed_escape_key_down = false;
        for slot in &mut self.slots {
            if slot.hold_active {
                slot.recover_stale_hold_if_released(now + 10.0, &mut events);
                slot.hold_active = false;
            }
            slot.reset_stuck_modifier_state();
        }
        events
    }

    pub fn watchdog_tick(&mut self, now: f64, session_mods_empty: bool) -> Vec<String> {
        let mut events = Vec::new();
        if session_mods_empty {
            for slot in &mut self.slots {
                slot.recover_stale_hold_if_released(now, &mut events);
                if slot.has_stuck_state(now, 3.0) {
                    slot.reset_stuck_modifier_state();
                }
            }
            if !self.slots.iter().any(|s| s.is_active_or_down()) {
                self.tracked_fn_down = false;
            }
        }
        events
    }

    pub fn handle_key_down(
        &mut self,
        keycode: u16,
        raw_flags: u64,
        is_auto_repeat: bool,
        now: f64,
    ) -> (bool, Vec<String>) {
        let mut events = Vec::new();
        if self.dictation_active && keycode == VK_ESCAPE {
            if !is_auto_repeat {
                self.dictation_active = false;
                self.consumed_escape_key_down = true;
                for slot in &mut self.slots {
                    if slot.action_prefix.starts_with("voice") {
                        slot.cancel_active_hold(now);
                    }
                }
                events.push("dictation_escape".to_string());
            }
            return (true, events);
        }
        if self.slots.is_empty() {
            return (false, events);
        }
        let active = extract_phys_mods(raw_flags, Some(keycode), false, &mut self.tracked_fn_down);
        let mut consumed = false;
        for slot in &mut self.slots {
            if slot.on_key_down(keycode, active, is_auto_repeat, now, &mut events) {
                consumed = true;
            }
        }
        (consumed, events)
    }

    pub fn handle_key_up(&mut self, keycode: u16, now: f64) -> (bool, Vec<String>) {
        let mut events = Vec::new();
        if keycode == VK_ESCAPE && self.consumed_escape_key_down {
            self.consumed_escape_key_down = false;
            return (true, events);
        }
        let mut consumed = false;
        for slot in &mut self.slots {
            if slot.on_key_up(keycode, now, &mut events) {
                consumed = true;
            }
        }
        (consumed, events)
    }

    pub fn handle_flags_changed(&mut self, keycode: u16, raw_flags: u64, now: f64) -> Vec<String> {
        let mut events = Vec::new();
        if self.slots.is_empty() {
            return events;
        }
        let active = extract_phys_mods(raw_flags, Some(keycode), true, &mut self.tracked_fn_down);

        // If any multi-modifier chord slot is now satisfied, suppress pending single-modifier subset slots
        // so e.g. pressing Fn then Option triggers ONLY the Fn+Option slot instead of both.
        let max_satisfied_chord_len = self
            .slots
            .iter()
            .filter(|s| s.is_chord_satisfied(active))
            .map(|s| s.modifier_requirement_count())
            .max()
            .unwrap_or(0);
        if max_satisfied_chord_len >= 2 {
            for slot in &mut self.slots {
                if slot.modifier_requirement_count() < max_satisfied_chord_len {
                    slot.suppress_pending_hold_for_superset();
                }
            }
        }

        for slot in &mut self.slots {
            slot.on_flags_changed(active, now, &mut events);
        }
        events
    }

    pub fn tick_timers(&mut self, now: f64) -> Vec<String> {
        let mut events = Vec::new();
        for slot in &mut self.slots {
            slot.tick_timers(now, &mut events);
        }
        events
    }
}

/// Utility helper returning every non-native key token emitted by `ShortcutTriggerPicker`.
pub fn all_picker_non_mod_key_tokens() -> Vec<&'static str> {
    let mut keys = vec![
        "A",
        "B",
        "C",
        "D",
        "E",
        "F",
        "G",
        "H",
        "I",
        "J",
        "K",
        "L",
        "M",
        "N",
        "O",
        "P",
        "Q",
        "R",
        "S",
        "T",
        "U",
        "V",
        "W",
        "X",
        "Y",
        "Z",
        "0",
        "1",
        "2",
        "3",
        "4",
        "5",
        "6",
        "7",
        "8",
        "9",
        "Space",
        "Tab",
        "Enter",
        "Backspace",
        "Delete",
        "Up",
        "Down",
        "Left",
        "Right",
        "Home",
        "End",
        "PageUp",
        "PageDown",
        "Minus",
        "Equal",
        "BracketLeft",
        "BracketRight",
        "Backslash",
        "Semicolon",
        "Quote",
        "Comma",
        "Period",
        "Slash",
        "Backquote",
        "F1",
        "F2",
        "F3",
        "F4",
        "F5",
        "F6",
        "F7",
        "F8",
        "F9",
        "F10",
        "F11",
        "F12",
        "F13",
        "F14",
        "F15",
        "F16",
        "F17",
        "F18",
        "F19",
        "F20",
    ];
    let mut dedup = HashSet::new();
    keys.retain(|k| dedup.insert(*k));
    keys
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn live_assist_shortcuts_need_a_free_key_combination() {
        let taken = [("Alt+Space", "Hover"), ("Alt+Shift+D", "Diktat")];
        for spec in [
            backtext_core::DEFAULT_LIVE_ASSIST_SHORTCUT,
            backtext_core::DEFAULT_CHEAT_SHEET_SHORTCUT,
        ] {
            assert!(matches!(
                plan_live_assist_shortcut(spec, &taken),
                Ok(Some(_))
            ));
        }
        assert_eq!(plan_live_assist_shortcut(" ", &taken), Ok(None));
        for spec in ["Shift+Alt+D", "Modifier:Fn", "DoubleTap:Option", "A"] {
            assert!(plan_live_assist_shortcut(spec, &taken).is_err(), "{spec}");
        }
    }

    use crate::controller::format_shortcut_display;

    fn slot(spec: &str, prefix: &str, hold: bool) -> ModifierSlotMachine {
        ModifierSlotMachine::parse(spec, prefix, hold)
            .unwrap_or_else(|| panic!("expected valid native spec: {spec}"))
    }

    #[test]
    fn carbon_shortcut_parser_accepts_every_picker_token_and_modifier() {
        let mod_combos = [
            "CommandOrControl+Shift",
            "Alt+Shift",
            "Control+Alt",
            "CommandOrControl",
            "Alt",
            "Control",
            "Shift",
        ];
        for key in all_picker_non_mod_key_tokens() {
            // Standalone F1..F12 parse via Carbon; F13..F20 route via native watcher or Carbon
            if key.starts_with('F') {
                assert!(
                    parse_carbon_shortcut(key).is_ok(),
                    "Standalone {key} must parse for Carbon"
                );
            }
            for m in mod_combos {
                let spec = format!("{m}+{key}");
                assert!(
                    parse_carbon_shortcut(&spec).is_ok(),
                    "Picker combo '{spec}' must parse cleanly for Carbon global shortcut"
                );
            }
        }
    }

    #[test]
    fn picker_to_backend_full_token_parity_matrix() {
        let native_specs = [
            "DoubleTap:Fn",
            "DoubleTap:RightOption",
            "DoubleTap:LeftOption",
            "DoubleTap:Option",
            "DoubleTap:RightCommand",
            "DoubleTap:LeftCommand",
            "DoubleTap:RightControl",
            "DoubleTap:RightShift",
            "Modifier:Fn",
            "Modifier:LeftOption",
            "Modifier:RightOption",
            "Modifier:Option",
            "Modifier:Fn+Option",
            "Modifier:Fn+RightOption",
            "Modifier:LeftControl+RightOption",
            "Modifier:Fn+LeftShift+RightCommand",
            "Fn+Space",
            "Fn+Tab",
            "Fn+Minus",
            "Fn+Backquote",
            "Fn+ArrowUp",
            "Fn+Up",
            "RightOption+D",
            "RightOption+E",
            "RightCommand+Space",
            "RightControl+K",
            "RightShift+Enter",
            "Fn+RightOption+Space",
            "F13",
            "F20",
        ];
        for spec in native_specs {
            assert!(
                is_modifier_only_shortcut(spec) && is_valid_modifier_only_shortcut(spec),
                "Spec '{spec}' must classify as valid native shortcut"
            );
            assert!(
                ModifierSlotMachine::parse(spec, "voice", true).is_some(),
                "Spec '{spec}' must construct ModifierSlotMachine"
            );
            assert!(
                !format_shortcut_display(spec).is_empty(),
                "Spec '{spec}' must format display label"
            );
        }
    }

    #[test]
    fn planner_routes_and_rejects_cross_slot_duplicates_including_aliases() {
        let ok = plan_shortcut_bindings("Alt+Space", "Modifier:Fn", "Modifier:Fn+Option", true)
            .expect("distinct slots must succeed");
        assert!(ok.hover_carbon().is_some());
        assert_eq!(ok.vt_native(), Some("Modifier:Fn"));
        assert_eq!(ok.vt_ctx_native(), Some("Modifier:Fn+Option"));

        // Alias conflict: Option+Space == Alt+Space
        let dup_carbon = plan_shortcut_bindings("Alt+Space", "Option+Space", "", true);
        assert!(dup_carbon.is_err());

        // Modifier order alias conflict: Modifier:Option+Fn == Modifier:Fn+Option
        let dup_mod = plan_shortcut_bindings(
            "Alt+Space",
            "Modifier:Fn+Option",
            "Modifier:Option+Fn",
            true,
        );
        assert!(dup_mod.is_err());

        // Disabled voice typing skips conflicts on empty/unused voice slots
        let disabled = plan_shortcut_bindings("Alt+Space", "Alt+Space", "Alt+Space", false);
        assert!(disabled.is_ok());
    }

    #[test]
    fn carbon_dispatcher_never_falls_through_to_hover_for_unknown_or_released_shortcuts() {
        // Unrecognized shortcut Pressed must NEVER open hover overlay
        assert_eq!(
            resolve_carbon_shortcut_action(
                false,
                false,
                false,
                false,
                false,
                false,
                ShortcutState::Pressed
            ),
            CarbonShortcutAction::Ignore
        );
        assert_eq!(
            resolve_carbon_shortcut_action(
                true,
                false,
                false,
                false,
                false,
                false,
                ShortcutState::Pressed
            ),
            CarbonShortcutAction::ToggleHover
        );
        assert_eq!(
            resolve_carbon_shortcut_action(
                true,
                false,
                false,
                false,
                false,
                false,
                ShortcutState::Released
            ),
            CarbonShortcutAction::Ignore
        );
        assert_eq!(
            resolve_carbon_shortcut_action(
                false,
                true,
                false,
                false,
                false,
                true,
                ShortcutState::Pressed
            ),
            CarbonShortcutAction::StartVoiceHold {
                with_screen_context: false
            }
        );
        assert_eq!(
            resolve_carbon_shortcut_action(
                false,
                false,
                true,
                false,
                false,
                true,
                ShortcutState::Pressed
            ),
            CarbonShortcutAction::StartVoiceHold {
                with_screen_context: true
            }
        );
        assert_eq!(
            resolve_carbon_shortcut_action(
                false,
                true,
                false,
                false,
                false,
                true,
                ShortcutState::Released
            ),
            CarbonShortcutAction::FinishVoiceHold
        );
        assert_eq!(
            resolve_carbon_shortcut_action(
                false,
                true,
                false,
                false,
                false,
                false,
                ShortcutState::Pressed
            ),
            CarbonShortcutAction::ToggleVoice {
                with_screen_context: false
            }
        );
        assert_eq!(
            resolve_carbon_shortcut_action(
                false,
                false,
                false,
                true,
                false,
                false,
                ShortcutState::Pressed
            ),
            CarbonShortcutAction::FinishDictationEnter
        );
        assert_eq!(
            resolve_carbon_shortcut_action(
                false,
                false,
                false,
                false,
                true,
                false,
                ShortcutState::Pressed
            ),
            CarbonShortcutAction::CancelDictationEscape
        );
    }

    #[test]
    fn fn_hold_and_toggle_work_reliably_including_short_and_long_holds() {
        // Hold mode: press Fn -> 100ms timer emits voice_down -> release Fn emits voice_up
        let mut eng = NativeHotkeyEngine::new(vec![slot("Modifier:Fn", "voice", true)]);
        assert!(eng
            .handle_flags_changed(VK_FUNCTION, MASK_SECONDARY_FN, 10.0)
            .is_empty());
        assert_eq!(eng.tick_timers(10.05), Vec::<String>::new());
        assert_eq!(eng.tick_timers(10.10), vec!["voice_down"]);
        assert_eq!(
            eng.handle_flags_changed(VK_FUNCTION, 0, 10.60),
            vec!["voice_up"]
        );

        // Toggle mode: tap Fn quickly OR up to 1.15s triggers voice_toggle
        let mut tog = NativeHotkeyEngine::new(vec![slot("Modifier:Fn", "voice", false)]);
        tog.handle_flags_changed(VK_FUNCTION, MASK_SECONDARY_FN, 20.0);
        assert_eq!(
            tog.handle_flags_changed(VK_FUNCTION, 0, 21.15),
            vec!["voice_toggle"]
        );
    }

    #[test]
    fn left_vs_right_option_side_specificity_is_strictly_isolated() {
        let mut eng = NativeHotkeyEngine::new(vec![slot("Modifier:RightOption", "voice", false)]);
        // Left Option down & up must NOT fire RightOption slot
        eng.handle_flags_changed(VK_LEFT_OPTION, MASK_OPTION | DEVICE_LOPT_MASK, 1.0);
        assert!(eng.handle_flags_changed(VK_LEFT_OPTION, 0, 1.15).is_empty());

        // Right Option down & up MUST fire
        eng.handle_flags_changed(VK_RIGHT_OPTION, MASK_OPTION | DEVICE_ROPT_MASK, 2.0);
        assert_eq!(
            eng.handle_flags_changed(VK_RIGHT_OPTION, 0, 2.15),
            vec!["voice_toggle"]
        );

        // Fallback flags without device-specific mask still distinguish VK_RIGHT_OPTION
        eng.handle_flags_changed(VK_RIGHT_OPTION, MASK_OPTION, 3.0);
        assert_eq!(
            eng.handle_flags_changed(VK_RIGHT_OPTION, 0, 3.15),
            vec!["voice_toggle"]
        );
    }

    #[test]
    fn double_tap_toggle_and_hold_work_and_typing_chord_contaminates_cleanly() {
        // DoubleTap:Fn Toggle
        let mut tog = NativeHotkeyEngine::new(vec![slot("DoubleTap:Fn", "voice", false)]);
        tog.handle_flags_changed(VK_FUNCTION, MASK_SECONDARY_FN, 1.00);
        assert!(tog.handle_flags_changed(VK_FUNCTION, 0, 1.08).is_empty());
        tog.handle_flags_changed(VK_FUNCTION, MASK_SECONDARY_FN, 1.20);
        assert_eq!(
            tog.handle_flags_changed(VK_FUNCTION, 0, 1.28),
            vec!["voice_toggle"]
        );

        // DoubleTap:RightOption Hold: tap, then tap-and-hold (>90ms) -> down, release -> up
        let mut hold = NativeHotkeyEngine::new(vec![slot("DoubleTap:RightOption", "voice", true)]);
        hold.handle_flags_changed(VK_RIGHT_OPTION, MASK_OPTION | DEVICE_ROPT_MASK, 5.00);
        hold.handle_flags_changed(VK_RIGHT_OPTION, 0, 5.08);
        hold.handle_flags_changed(VK_RIGHT_OPTION, MASK_OPTION | DEVICE_ROPT_MASK, 5.20);
        assert!(hold.tick_timers(5.25).is_empty());
        assert_eq!(hold.tick_timers(5.295), vec!["voice_down"]);
        assert_eq!(
            hold.handle_flags_changed(VK_RIGHT_OPTION, 0, 6.10),
            vec!["voice_up"]
        );

        // Typing Option+L ('@') must contaminate DoubleTap:Option and never trigger
        let mut opt = NativeHotkeyEngine::new(vec![slot("DoubleTap:Option", "voice", false)]);
        opt.handle_flags_changed(VK_LEFT_OPTION, MASK_OPTION | DEVICE_LOPT_MASK, 10.0);
        opt.handle_key_down(
            37, /* L */
            MASK_OPTION | DEVICE_LOPT_MASK,
            false,
            10.05,
        );
        opt.handle_key_up(37, 10.09);
        assert!(opt
            .handle_flags_changed(VK_LEFT_OPTION, 0, 10.12)
            .is_empty());
        opt.handle_flags_changed(VK_LEFT_OPTION, MASK_OPTION | DEVICE_LOPT_MASK, 10.22);
        assert!(opt
            .handle_flags_changed(VK_LEFT_OPTION, 0, 10.30)
            .is_empty());
    }

    #[test]
    fn chord_and_superset_slot_arbitration_fires_only_exact_chord() {
        // User has voice = Modifier:Fn and voice_context = Modifier:Fn+Option
        // Pressing Fn then Option within <80ms must fire ONLY voice_context!
        let mut eng = NativeHotkeyEngine::new(vec![
            slot("Modifier:Fn", "voice", true),
            slot("Modifier:Fn+Option", "voice_context", true),
        ]);
        assert!(eng
            .handle_flags_changed(VK_FUNCTION, MASK_SECONDARY_FN, 1.00)
            .is_empty());
        assert!(eng
            .handle_flags_changed(
                VK_LEFT_OPTION,
                MASK_SECONDARY_FN | MASK_OPTION | DEVICE_LOPT_MASK,
                1.03
            )
            .is_empty());
        // At 1.12 only voice_context_down should fire, NOT voice_down!
        assert_eq!(eng.tick_timers(1.12), vec!["voice_context_down"]);
        // Releasing both keys (even slightly staggered) emits voice_context_up once
        assert_eq!(
            eng.handle_flags_changed(VK_LEFT_OPTION, MASK_SECONDARY_FN, 1.80),
            vec!["voice_context_up"]
        );
        assert!(eng.handle_flags_changed(VK_FUNCTION, 0, 1.83).is_empty());
    }

    #[test]
    fn extended_key_combos_handle_hold_early_mod_release_autorepeat_and_spurious_fn() {
        let mut eng = NativeHotkeyEngine::new(vec![slot("Fn+Space", "voice", true)]);
        eng.handle_flags_changed(VK_FUNCTION, MASK_SECONDARY_FN, 1.00);
        // Press Space with Fn held -> consumed + voice_down
        let (consumed, ev) = eng.handle_key_down(49, MASK_SECONDARY_FN, false, 1.05);
        assert!(consumed);
        assert_eq!(ev, vec!["voice_down"]);
        // Auto-repeat is consumed without double-emitting
        let (consumed_rep, ev_rep) = eng.handle_key_down(49, MASK_SECONDARY_FN, true, 1.35);
        assert!(consumed_rep);
        assert!(ev_rep.is_empty());
        // User releases Fn BEFORE releasing Space -> ends hold cleanly!
        let ev_mod_rel = eng.handle_flags_changed(VK_FUNCTION, 0, 1.60);
        assert_eq!(ev_mod_rel, vec!["voice_up"]);
        // Releasing Space afterwards still consumes keyUp without double-emitting _up
        let (consumed_up, ev_up) = eng.handle_key_up(49, 1.65);
        assert!(consumed_up);
        assert!(ev_up.is_empty());

        // Standalone F13 with spurious macOS SecondaryFn flag must still trigger F13 slot
        let mut f13 = NativeHotkeyEngine::new(vec![slot("F13", "hover", false)]);
        let (c13, e13) = f13.handle_key_down(105 /* F13 */, MASK_SECONDARY_FN, false, 2.0);
        assert!(c13);
        assert_eq!(e13, vec!["hover_toggle"]);
    }

    #[test]
    fn escape_cancel_dictation_active_toggle_and_watchdog_recovery_never_swallow_next_press() {
        let mut eng = NativeHotkeyEngine::new(vec![slot("Modifier:Fn", "voice", true)]);

        // Start hold -> dictation becomes active -> Escape cancels and consumes Escape keyDown+keyUp
        eng.handle_flags_changed(VK_FUNCTION, MASK_SECONDARY_FN, 1.00);
        assert_eq!(eng.tick_timers(1.10), vec!["voice_down"]);
        eng.set_dictation_active(true);

        let (esc_down, ev_esc) = eng.handle_key_down(VK_ESCAPE, MASK_SECONDARY_FN, false, 1.50);
        assert!(esc_down);
        assert_eq!(ev_esc, vec!["dictation_escape"]);
        let (esc_up, _) = eng.handle_key_up(VK_ESCAPE, 1.55);
        assert!(esc_up);

        // User releases Fn after Escape
        assert!(eng.handle_flags_changed(VK_FUNCTION, 0, 1.65).is_empty());

        // Immediately pressing Fn again MUST work (not swallowed by late dictation_active=0!)
        eng.set_dictation_active(false);
        eng.handle_flags_changed(VK_FUNCTION, MASK_SECONDARY_FN, 1.80);
        assert_eq!(eng.tick_timers(1.90), vec!["voice_down"]);

        // Simulate Secure Keyboard Entry swallowing Fn release -> watchdog recovers after >=1.5s when session mods empty
        assert!(eng.watchdog_tick(2.50, true).is_empty());
        assert_eq!(eng.watchdog_tick(3.50, true), vec!["voice_up"]);

        // Next press after recovery works immediately
        eng.handle_flags_changed(VK_FUNCTION, MASK_SECONDARY_FN, 4.00);
        assert_eq!(eng.tick_timers(4.10), vec!["voice_down"]);
    }

    #[test]
    fn polled_modifier_snapshot_trusts_device_masks_and_ignores_aliased_left_keystate() {
        struct FamilyCase {
            name: &'static str,
            fam_mask: u64,
            dev_l: u64,
            dev_r: u64,
            vk_l: u16,
            vk_r: u16,
            pick: fn(&ModifierSnapshot) -> (bool, bool, bool),
        }
        let families = [
            FamilyCase {
                name: "Shift",
                fam_mask: MASK_SHIFT,
                dev_l: DEVICE_LSHIFT_MASK,
                dev_r: DEVICE_RSHIFT_MASK,
                vk_l: VK_LEFT_SHIFT,
                vk_r: VK_RIGHT_SHIFT,
                pick: |s| (s.shift, s.left_shift, s.right_shift),
            },
            FamilyCase {
                name: "Option",
                fam_mask: MASK_OPTION,
                dev_l: DEVICE_LOPT_MASK,
                dev_r: DEVICE_ROPT_MASK,
                vk_l: VK_LEFT_OPTION,
                vk_r: VK_RIGHT_OPTION,
                pick: |s| (s.option, s.left_option, s.right_option),
            },
            FamilyCase {
                name: "Command",
                fam_mask: MASK_COMMAND,
                dev_l: DEVICE_LCMD_MASK,
                dev_r: DEVICE_RCMD_MASK,
                vk_l: VK_LEFT_COMMAND,
                vk_r: VK_RIGHT_COMMAND,
                pick: |s| (s.command, s.left_command, s.right_command),
            },
            FamilyCase {
                name: "Control",
                fam_mask: MASK_CONTROL,
                dev_l: DEVICE_LCTL_MASK,
                dev_r: DEVICE_RCTL_MASK,
                vk_l: VK_LEFT_CONTROL,
                vk_r: VK_RIGHT_CONTROL,
                pick: |s| (s.control, s.left_control, s.right_control),
            },
        ];

        for FamilyCase {
            name,
            fam_mask,
            dev_l,
            dev_r,
            vk_l,
            vk_r,
            pick,
        } in families
        {
            // Right modifier pressed: device mask is right-only, legacy base vk_l aliases true.
            let mut queried = Vec::new();
            let right_only = build_modifier_snapshot(fam_mask | dev_r, |vk| {
                queried.push(vk);
                vk == vk_l || vk == vk_r
            });
            assert_eq!(pick(&right_only), (true, false, true), "{name} right-only");
            assert!(
                !queried.contains(&vk_l) && !queried.contains(&vk_r),
                "{name} should not poll keyState when device mask is set"
            );

            // Right modifier pressed with only vk_l returning true and vk_r false still stays right-only.
            let right_only_stale_l = build_modifier_snapshot(fam_mask | dev_r, |vk| vk == vk_l);
            assert_eq!(
                pick(&right_only_stale_l),
                (true, false, true),
                "{name} right-only with stale left"
            );

            // Left modifier pressed: device mask is left-only.
            let left_only =
                build_modifier_snapshot(fam_mask | dev_l, |vk| vk == vk_l || vk == vk_r);
            assert_eq!(pick(&left_only), (true, true, false), "{name} left-only");

            // Both physical modifiers pressed simultaneously: both device masks set.
            let both = build_modifier_snapshot(fam_mask | dev_l | dev_r, |_| false);
            assert_eq!(pick(&both), (true, true, true), "{name} both sides");

            // Fallback (family mask without device bits) prefers vk_r exclusively when both return true.
            let fallback_right = build_modifier_snapshot(fam_mask, |vk| vk == vk_l || vk == vk_r);
            assert_eq!(
                pick(&fallback_right),
                (true, false, true),
                "{name} fallback prefers right when aliased"
            );

            // Fallback when only vk_l is down returns left-only.
            let fallback_left = build_modifier_snapshot(fam_mask, |vk| vk == vk_l);
            assert_eq!(
                pick(&fallback_left),
                (true, true, false),
                "{name} fallback left"
            );

            // Fallback when neither keyState returns true stays generic (any=true, left=false, right=false).
            let fallback_generic = build_modifier_snapshot(fam_mask, |_| false);
            assert_eq!(
                pick(&fallback_generic),
                (true, false, false),
                "{name} fallback generic"
            );

            // Released (family mask cleared): stale keyState or stale device bits never leak through.
            let released = build_modifier_snapshot(dev_l | dev_r, |vk| vk == vk_l || vk == vk_r);
            assert_eq!(pick(&released), (false, false, false), "{name} released");
        }
    }

    #[test]
    fn extract_phys_mods_fallback_does_not_alias_left_alongside_right() {
        let mut tracked_fn = false;
        let d_keycode = Some(2u16);
        let cases = [
            (
                MASK_SHIFT,
                VK_LEFT_SHIFT,
                VK_RIGHT_SHIFT,
                phys_mod::LEFT_SHIFT,
                phys_mod::RIGHT_SHIFT,
            ),
            (
                MASK_OPTION,
                VK_LEFT_OPTION,
                VK_RIGHT_OPTION,
                phys_mod::LEFT_OPTION,
                phys_mod::RIGHT_OPTION,
            ),
            (
                MASK_COMMAND,
                VK_LEFT_COMMAND,
                VK_RIGHT_COMMAND,
                phys_mod::LEFT_COMMAND,
                phys_mod::RIGHT_COMMAND,
            ),
            (
                MASK_CONTROL,
                VK_LEFT_CONTROL,
                VK_RIGHT_CONTROL,
                phys_mod::LEFT_CONTROL,
                phys_mod::RIGHT_CONTROL,
            ),
        ];

        for (fam_mask, vk_l, vk_r, left_bit, right_bit) in cases {
            let mods = extract_phys_mods_with_key_state(
                fam_mask,
                d_keycode,
                false,
                &mut tracked_fn,
                |vk| vk == vk_l || vk == vk_r,
            );
            assert_eq!(mods, right_bit);

            let mods_left_only = extract_phys_mods_with_key_state(
                fam_mask,
                d_keycode,
                false,
                &mut tracked_fn,
                |vk| vk == vk_l,
            );
            assert_eq!(mods_left_only, left_bit);

            let mods_default = extract_phys_mods_with_key_state(
                fam_mask,
                d_keycode,
                false,
                &mut tracked_fn,
                |_| false,
            );
            assert_eq!(mods_default, left_bit);
        }

        // Intentional simultaneous Left+Right Shift via device masks stays both.
        let both = extract_phys_mods_with_key_state(
            MASK_SHIFT | DEVICE_LSHIFT_MASK | DEVICE_RSHIFT_MASK,
            d_keycode,
            false,
            &mut tracked_fn,
            |_| false,
        );
        assert_eq!(both, phys_mod::LEFT_SHIFT | phys_mod::RIGHT_SHIFT);
    }
}
