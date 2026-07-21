use crate::config::RuleConfig;
use std::time::{Duration, Instant};

#[derive(Debug)]
enum State {
    Uninitialized,
    Suppressed,
    Armed,
    Pending { since: Instant },
    Active,
}

#[derive(Debug)]
pub struct RuleEngine {
    rule: RuleConfig,
    state: State,
}

impl RuleEngine {
    pub fn new(rule: RuleConfig) -> Self {
        Self {
            rule,
            state: State::Uninitialized,
        }
    }

    pub fn rule(&self) -> &RuleConfig {
        &self.rule
    }

    /// Returns true exactly once for each stable entry into the configured angle range.
    pub fn update(&mut self, angle: f64, now: Instant) -> bool {
        match self.state {
            State::Uninitialized => {
                self.state = if self.in_entry_range(angle) {
                    State::Suppressed
                } else {
                    State::Armed
                };
                false
            }
            State::Suppressed => {
                if !self.in_rearm_zone(angle) {
                    self.state = State::Armed;
                }
                false
            }
            State::Armed => {
                if !self.in_entry_range(angle) {
                    return false;
                }
                if self.rule.hold_ms == 0 {
                    self.state = State::Active;
                    true
                } else {
                    self.state = State::Pending { since: now };
                    false
                }
            }
            State::Pending { since } => {
                if !self.in_entry_range(angle) {
                    self.state = State::Armed;
                    return false;
                }
                if now.saturating_duration_since(since) >= Duration::from_millis(self.rule.hold_ms)
                {
                    self.state = State::Active;
                    true
                } else {
                    false
                }
            }
            State::Active => {
                if !self.in_rearm_zone(angle) {
                    self.state = State::Armed;
                }
                false
            }
        }
    }

    /// Sensor errors and wake gaps must never complete a pending trigger.
    pub fn reset_after_sensor_gap(&mut self) {
        self.state = State::Uninitialized;
    }

    fn in_entry_range(&self, angle: f64) -> bool {
        self.rule.min_angle.is_none_or(|min| angle >= min)
            && self.rule.max_angle.is_none_or(|max| angle <= max)
    }

    fn in_rearm_zone(&self, angle: f64) -> bool {
        self.rule
            .min_angle
            .is_none_or(|min| angle >= min - self.rule.hysteresis_deg)
            && self
                .rule
                .max_angle
                .is_none_or(|max| angle <= max + self.rule.hysteresis_deg)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn below_rule(hold_ms: u64) -> RuleConfig {
        RuleConfig {
            name: "close".into(),
            enabled: true,
            min_angle: None,
            max_angle: Some(25.0),
            hold_ms,
            hysteresis_deg: 5.0,
            program: "/usr/bin/true".into(),
            args: Vec::new(),
        }
    }

    #[test]
    fn suppresses_action_at_startup() {
        let now = Instant::now();
        let mut engine = RuleEngine::new(below_rule(0));

        assert!(!engine.update(10.0, now));
        assert!(!engine.update(31.0, now));
        assert!(engine.update(20.0, now));
        assert!(!engine.update(19.0, now));
    }

    #[test]
    fn arms_when_starting_only_inside_hysteresis_band() {
        let now = Instant::now();
        let mut engine = RuleEngine::new(below_rule(0));

        assert!(!engine.update(27.0, now));
        assert!(engine.update(20.0, now + Duration::from_millis(10)));
    }

    #[test]
    fn applies_hold_and_hysteresis() {
        let now = Instant::now();
        let mut engine = RuleEngine::new(below_rule(500));

        assert!(!engine.update(90.0, now));
        assert!(!engine.update(24.0, now + Duration::from_millis(10)));
        assert!(!engine.update(24.0, now + Duration::from_millis(400)));
        assert!(engine.update(24.0, now + Duration::from_millis(510)));

        assert!(!engine.update(27.0, now + Duration::from_millis(600)));
        assert!(!engine.update(24.0, now + Duration::from_millis(700)));
        assert!(!engine.update(31.0, now + Duration::from_millis(800)));
        assert!(!engine.update(24.0, now + Duration::from_millis(900)));
        assert!(engine.update(24.0, now + Duration::from_millis(1_400)));
    }

    #[test]
    fn cancels_pending_trigger_when_angle_bounces() {
        let now = Instant::now();
        let mut engine = RuleEngine::new(below_rule(500));

        engine.update(90.0, now);
        engine.update(24.0, now + Duration::from_millis(10));
        engine.update(26.0, now + Duration::from_millis(400));
        engine.update(24.0, now + Duration::from_millis(450));

        assert!(!engine.update(24.0, now + Duration::from_millis(800)));
        assert!(engine.update(24.0, now + Duration::from_millis(950)));
    }

    #[test]
    fn sensor_gap_cannot_complete_pending_trigger() {
        let now = Instant::now();
        let mut engine = RuleEngine::new(below_rule(500));

        engine.update(90.0, now);
        engine.update(24.0, now + Duration::from_millis(10));
        engine.reset_after_sensor_gap();

        assert!(!engine.update(24.0, now + Duration::from_secs(10)));
        assert!(!engine.update(24.0, now + Duration::from_secs(11)));
        assert!(!engine.update(31.0, now + Duration::from_secs(12)));
        assert!(!engine.update(24.0, now + Duration::from_secs(13)));
        assert!(engine.update(24.0, now + Duration::from_millis(13_500)));
    }
}
