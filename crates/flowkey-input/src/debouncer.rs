use std::collections::HashMap;

use flowkey_core::config::KeyRescueConfig;

pub const VK_BACK: u16 = 0x08;
pub const VK_SPACE: u16 = 0x20;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyEventKind {
    KeyDown,
    KeyUp,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HookDecision {
    Allow,
    BlockChatter,
    BlockStuckRepeat,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DebouncerStats {
    pub blocked_space_chatter: u64,
    pub blocked_backspace_chatter: u64,
    pub blocked_stuck_repeats: u64,
}

#[derive(Debug, Clone, Default)]
struct KeyState {
    is_down: bool,
    down_since_ms: u64,
    last_down_ms: Option<u64>,
    last_up_ms: Option<u64>,
    repeat_count: u64,
    last_allowed_repeat_ms: Option<u64>,
}

#[derive(Debug, Clone)]
pub struct StuckKeyDebouncer {
    cfg: KeyRescueConfig,
    paused: bool,
    stats: DebouncerStats,
    states: HashMap<u16, KeyState>,
}

impl StuckKeyDebouncer {
    pub fn new(cfg: KeyRescueConfig) -> Self {
        Self {
            cfg,
            paused: false,
            stats: DebouncerStats::default(),
            states: HashMap::new(),
        }
    }

    pub fn update_config(&mut self, cfg: KeyRescueConfig) {
        self.cfg = cfg;
    }

    pub fn set_paused(&mut self, paused: bool) {
        self.paused = paused;
    }

    pub fn is_paused(&self) -> bool {
        self.paused
    }

    pub fn stats(&self) -> DebouncerStats {
        self.stats
    }

    pub fn reset_stats(&mut self) {
        self.stats = DebouncerStats::default();
    }

    fn is_managed(&self, vk: u16) -> bool {
        vk == VK_SPACE || vk == VK_BACK || self.cfg.extra_debounced_vks.contains(&vk)
    }

    pub fn on_key_event(
        &mut self,
        vk: u16,
        kind: KeyEventKind,
        is_injected: bool,
        now_ms: u64,
    ) -> HookDecision {
        if is_injected || self.paused || !self.cfg.enabled {
            return HookDecision::Allow;
        }

        if !self.is_managed(vk) {
            return HookDecision::Allow;
        }

        let state = self.states.entry(vk).or_default();

        match kind {
            KeyEventKind::KeyUp => {
                state.is_down = false;
                state.last_up_ms = Some(now_ms);
                state.repeat_count = 0;
                state.last_allowed_repeat_ms = None;
                HookDecision::Allow
            }
            KeyEventKind::KeyDown => {
                if !state.is_down {
                    let chatter_ms = match vk {
                        VK_SPACE => self.cfg.space_chatter_ms,
                        VK_BACK => self.cfg.backspace_chatter_ms,
                        _ => self.cfg.space_chatter_ms.min(self.cfg.backspace_chatter_ms),
                    };

                    let up_chatter = state
                        .last_up_ms
                        .is_some_and(|up| now_ms.saturating_sub(up) < chatter_ms);
                    let down_chatter = state
                        .last_down_ms
                        .is_some_and(|dn| now_ms.saturating_sub(dn) < chatter_ms);

                    if up_chatter || down_chatter {
                        match vk {
                            VK_SPACE => self.stats.blocked_space_chatter += 1,
                            VK_BACK => self.stats.blocked_backspace_chatter += 1,
                            _ => self.stats.blocked_stuck_repeats += 1,
                        }
                        return HookDecision::BlockChatter;
                    }

                    state.is_down = true;
                    state.down_since_ms = now_ms;
                    state.last_down_ms = Some(now_ms);
                    state.repeat_count = 0;
                    state.last_allowed_repeat_ms = Some(now_ms);
                    HookDecision::Allow
                } else {
                    match vk {
                        VK_SPACE => {
                            if self.cfg.space_block_autorepeat
                                || now_ms.saturating_sub(state.down_since_ms)
                                    >= self.cfg.space_stuck_hold_ms
                            {
                                self.stats.blocked_stuck_repeats += 1;
                                HookDecision::BlockStuckRepeat
                            } else {
                                state.repeat_count = state.repeat_count.saturating_add(1);
                                state.last_allowed_repeat_ms = Some(now_ms);
                                HookDecision::Allow
                            }
                        }
                        VK_BACK => {
                            let min_interval =
                                1000 / u64::from(self.cfg.backspace_max_repeats_per_sec.max(1));
                            let burst_exceeded =
                                state.repeat_count >= u64::from(self.cfg.backspace_max_burst);
                            let too_fast = state
                                .last_allowed_repeat_ms
                                .is_some_and(|prev| now_ms.saturating_sub(prev) < min_interval);

                            if burst_exceeded || too_fast {
                                self.stats.blocked_stuck_repeats += 1;
                                HookDecision::BlockStuckRepeat
                            } else {
                                state.repeat_count = state.repeat_count.saturating_add(1);
                                state.last_allowed_repeat_ms = Some(now_ms);
                                HookDecision::Allow
                            }
                        }
                        _ => {
                            if now_ms.saturating_sub(state.down_since_ms)
                                >= self.cfg.space_stuck_hold_ms
                            {
                                self.stats.blocked_stuck_repeats += 1;
                                HookDecision::BlockStuckRepeat
                            } else {
                                state.repeat_count = state.repeat_count.saturating_add(1);
                                state.last_allowed_repeat_ms = Some(now_ms);
                                HookDecision::Allow
                            }
                        }
                    }
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn default_cfg() -> KeyRescueConfig {
        KeyRescueConfig::default()
    }

    #[test]
    fn injected_events_always_bypass() {
        let mut debouncer = StuckKeyDebouncer::new(default_cfg());
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1000),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyUp, false, 1010),
            HookDecision::Allow
        );
        // Would chatter if physical, but injected MUST always allow.
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, true, 1020),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, true, 1020),
            HookDecision::Allow
        );
        assert_eq!(debouncer.stats(), DebouncerStats::default());
    }

    #[test]
    fn paused_and_disabled_always_allow() {
        let mut debouncer = StuckKeyDebouncer::new(default_cfg());
        debouncer.set_paused(true);
        assert!(debouncer.is_paused());

        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 100),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 110),
            HookDecision::Allow
        );

        debouncer.set_paused(false);
        assert!(!debouncer.is_paused());

        let mut disabled_cfg = default_cfg();
        disabled_cfg.enabled = false;
        debouncer.update_config(disabled_cfg);
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 200),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 205),
            HookDecision::Allow
        );
        assert_eq!(debouncer.stats(), DebouncerStats::default());
    }

    #[test]
    fn unmanaged_keys_pass_through() {
        let mut debouncer = StuckKeyDebouncer::new(default_cfg());
        let vk_a = 0x41;
        assert_eq!(
            debouncer.on_key_event(vk_a, KeyEventKind::KeyDown, false, 100),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(vk_a, KeyEventKind::KeyDown, false, 105),
            HookDecision::Allow
        );
        assert_eq!(debouncer.stats(), DebouncerStats::default());
    }

    #[test]
    fn keyup_is_never_swallowed() {
        let mut debouncer = StuckKeyDebouncer::new(default_cfg());
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyUp, false, 10),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 20),
            HookDecision::BlockChatter
        );
        // Even immediately after a blocked down, KeyUp is still allowed.
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyUp, false, 25),
            HookDecision::Allow
        );
    }

    #[test]
    fn space_chatter_blocks_bounce_after_keyup_and_keydown() {
        let mut debouncer = StuckKeyDebouncer::new(default_cfg());
        // Initial press at t=1000
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1000),
            HookDecision::Allow
        );
        // Released at t=1040
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyUp, false, 1040),
            HookDecision::Allow
        );
        // Bounce at t=1060 (< 65ms since up at 1040 AND < 65ms since down at 1000)
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1060),
            HookDecision::BlockChatter
        );
        assert_eq!(debouncer.stats().blocked_space_chatter, 1);

        // Next clean press at t=1105 (>= 65ms since up at 1040)
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1105),
            HookDecision::Allow
        );
    }

    #[test]
    fn space_blocks_autorepeat_when_configured_and_allows_limited_hold_when_disabled() {
        let mut debouncer = StuckKeyDebouncer::new(default_cfg());
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1000),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1050),
            HookDecision::BlockStuckRepeat
        );
        assert_eq!(debouncer.stats().blocked_stuck_repeats, 1);

        // Now disable space_block_autorepeat; should allow up to space_stuck_hold_ms
        let mut cfg = default_cfg();
        cfg.space_block_autorepeat = false;
        cfg.space_stuck_hold_ms = 380;
        let mut d2 = StuckKeyDebouncer::new(cfg);
        assert_eq!(
            d2.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1000),
            HookDecision::Allow
        );
        assert_eq!(
            d2.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1200),
            HookDecision::Allow
        );
        assert_eq!(
            d2.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1380),
            HookDecision::BlockStuckRepeat
        );
        assert_eq!(d2.stats().blocked_stuck_repeats, 1);
    }

    #[test]
    fn backspace_chatter_rate_limit_and_burst_cap() {
        let mut cfg = default_cfg();
        cfg.backspace_chatter_ms = 75;
        cfg.backspace_max_repeats_per_sec = 10; // min_interval = 100ms
        cfg.backspace_max_burst = 3;
        let mut debouncer = StuckKeyDebouncer::new(cfg);

        // Chatter test
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 1000),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyUp, false, 1020),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 1080),
            HookDecision::BlockChatter
        );
        assert_eq!(debouncer.stats().blocked_backspace_chatter, 1);

        // Fresh press at t=1200, then hold
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 1200),
            HookDecision::Allow
        );
        // Too fast repeat (50ms < 100ms)
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 1250),
            HookDecision::BlockStuckRepeat
        );
        // 3 allowed repeats spaced 100ms apart
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 1300),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 1400),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 1500),
            HookDecision::Allow
        );
        // 4th repeat exceeds backspace_max_burst (3)
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 1600),
            HookDecision::BlockStuckRepeat
        );
        assert_eq!(debouncer.stats().blocked_stuck_repeats, 2);

        // KeyUp resets repeat_count
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyUp, false, 1650),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 1750),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 1850),
            HookDecision::Allow
        );
    }

    #[test]
    fn extra_debounced_vks_and_reset_stats() {
        let mut cfg = default_cfg();
        let vk_enter = 0x0D;
        cfg.extra_debounced_vks = vec![vk_enter];
        cfg.space_chatter_ms = 65;
        cfg.backspace_chatter_ms = 75;
        cfg.space_stuck_hold_ms = 300;
        let mut debouncer = StuckKeyDebouncer::new(cfg);

        assert_eq!(
            debouncer.on_key_event(vk_enter, KeyEventKind::KeyDown, false, 1000),
            HookDecision::Allow
        );
        // Within stuck hold -> allow
        assert_eq!(
            debouncer.on_key_event(vk_enter, KeyEventKind::KeyDown, false, 1200),
            HookDecision::Allow
        );
        // Past stuck hold -> block
        assert_eq!(
            debouncer.on_key_event(vk_enter, KeyEventKind::KeyDown, false, 1300),
            HookDecision::BlockStuckRepeat
        );
        // Release & quick bounce (< min(65, 75) = 65ms)
        assert_eq!(
            debouncer.on_key_event(vk_enter, KeyEventKind::KeyUp, false, 1310),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(vk_enter, KeyEventKind::KeyDown, false, 1350),
            HookDecision::BlockChatter
        );
        assert_eq!(debouncer.stats().blocked_stuck_repeats, 2);

        debouncer.reset_stats();
        assert_eq!(debouncer.stats(), DebouncerStats::default());
    }

    #[test]
    fn blocked_chatter_does_not_mark_key_down_and_boundary_allows() {
        let mut cfg = default_cfg();
        cfg.space_chatter_ms = 65;
        let mut debouncer = StuckKeyDebouncer::new(cfg);

        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1000),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyUp, false, 1010),
            HookDecision::Allow
        );
        // Blocked chatter at t=1050 (40ms < 65ms)
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1050),
            HookDecision::BlockChatter
        );
        // Exactly at 65ms since KeyUp (1010 + 65 = 1075) -> allowed as fresh KeyDown (NOT BlockStuckRepeat!)
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1075),
            HookDecision::Allow
        );
        assert_eq!(debouncer.stats().blocked_space_chatter, 1);
        assert_eq!(debouncer.stats().blocked_stuck_repeats, 0);
    }

    #[test]
    fn down_chatter_blocks_even_if_up_happened_earlier_or_same_ms() {
        let mut cfg = default_cfg();
        cfg.space_chatter_ms = 65;
        let mut debouncer = StuckKeyDebouncer::new(cfg);

        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1000),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyUp, false, 1000),
            HookDecision::Allow
        );
        // 64ms after both down & up -> blocked
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1064),
            HookDecision::BlockChatter
        );
    }

    #[test]
    fn per_vk_state_isolation_and_update_config() {
        let mut cfg = default_cfg();
        cfg.space_chatter_ms = 100;
        cfg.backspace_chatter_ms = 20;
        let mut debouncer = StuckKeyDebouncer::new(cfg.clone());

        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1000),
            HookDecision::Allow
        );
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyUp, false, 1010),
            HookDecision::Allow
        );
        // Backspace at t=1020 is completely independent of spacebar chatter
        assert_eq!(
            debouncer.on_key_event(VK_BACK, KeyEventKind::KeyDown, false, 1020),
            HookDecision::Allow
        );

        // Update config to tighten space chatter window
        cfg.space_chatter_ms = 30;
        debouncer.update_config(cfg);
        // 1050 - 1010 = 40ms >= 30ms -> allowed now
        assert_eq!(
            debouncer.on_key_event(VK_SPACE, KeyEventKind::KeyDown, false, 1050),
            HookDecision::Allow
        );
    }
}
