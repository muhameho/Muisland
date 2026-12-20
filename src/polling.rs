//! Per-account quota scheduling. Account changes never bypass a cooldown.
pub const ACTIVE_SECONDS: f32 = 30.;
/// Anthropic rejects most usage reads made every 30 seconds (10 of 16 when
/// measured) and few made every 75 (1 of 8).
pub const ACTIVE_CLAUDE_SECONDS: f32 = 75.;
pub const OTHER_SECONDS: f32 = 120.;
pub const IDENTITY_SECONDS: f32 = 5.;
/// How long a reading stays on screen. At the 30-second pace this covers five
/// failed refreshes in a row (1 + 2 + 4 + 8 + 15 minutes of backoff).
pub const SHOW_SECONDS: u64 = 1860;
/// Seconds between successful reads of one account.
pub fn pace(provider: usize, active: bool) -> f32 {
    match (active, provider) {
        (false, _) => OTHER_SECONDS,
        (true, 1) => ACTIVE_SECONDS,
        (true, _) => ACTIVE_CLAUDE_SECONDS,
    }
}
#[derive(Clone, Default)]
pub struct PollState {
    next_at: f32,
    last_attempt: Option<f32>,
    failures: u32,
}
impl PollState {
    pub fn due(&self, now: f32, pace: f32) -> bool {
        if now >= self.next_at {
            return true;
        }
        self.failures == 0
            && self
                .last_attempt
                .is_some_and(|last| now - last >= pace)
    }
    pub fn success(&mut self, now: f32, pace: f32) {
        self.last_attempt = Some(now);
        self.failures = 0;
        self.next_at = now + pace;
    }
    pub fn failure(
        &mut self,
        now: f32,
        pace: f32,
        retry_after: Option<u64>,
        auth_required: bool,
    ) {
        self.last_attempt = Some(now);
        self.failures = self.failures.saturating_add(1);
        // A 429 is routine here: the server rejects many reads and usually
        // allows an immediate retry. Keep the normal pace, never earlier than
        // it asks, and slow down only when rejections keep coming.
        let doublings = if retry_after.is_some() {
            self.failures.saturating_sub(5).min(3)
        } else {
            self.failures.min(5)
        };
        let backoff = (pace * 2f32.powi(doublings as i32)).min(900.);
        self.next_at = now
            + backoff
                .max(retry_after.unwrap_or(0) as f32)
                .max(if auth_required { 900. } else { 0. });
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn active_refreshes_in_thirty_seconds_and_other_accounts_in_two_minutes() {
        let mut p = PollState::default();
        assert!(p.due(0., OTHER_SECONDS));
        p.success(10., ACTIVE_SECONDS);
        assert!(!p.due(39., ACTIVE_SECONDS));
        assert!(p.due(40., ACTIVE_SECONDS));
        p.success(40., OTHER_SECONDS);
        assert!(!p.due(159., OTHER_SECONDS));
        assert!(p.due(160., OTHER_SECONDS));
        assert!(p.due(70., ACTIVE_SECONDS));
    }
    #[test]
    fn claude_is_read_slower_than_codex_and_still_within_the_alert_window() {
        assert_eq!(pace(1, true), ACTIVE_SECONDS);
        assert_eq!(pace(0, true), ACTIVE_CLAUDE_SECONDS);
        assert_eq!(pace(0, false), OTHER_SECONDS);
        // Usage alerts ignore readings older than 90 seconds.
        assert!(pace(0, true) < 90.);
    }
    #[test]
    fn rate_limit_cannot_be_bypassed_by_switching_to_the_account() {
        let mut p = PollState::default();
        p.failure(10., OTHER_SECONDS, Some(600), false);
        assert!(!p.due(300., ACTIVE_SECONDS));
        assert!(!p.due(609., OTHER_SECONDS));
        assert!(p.due(610., ACTIVE_SECONDS));
    }
    #[test]
    fn brief_rate_limits_keep_the_normal_pace_until_they_persist() {
        let mut p = PollState::default();
        let mut now = 0.;
        for _ in 0..5 {
            p.failure(now, ACTIVE_SECONDS, Some(1), false);
            assert_eq!(p.next_at - now, ACTIVE_SECONDS);
            now = p.next_at;
        }
        for _ in 0..10 {
            p.failure(now, ACTIVE_SECONDS, Some(1), false);
            assert!(p.next_at - now > ACTIVE_SECONDS);
            now = p.next_at;
        }
        assert_eq!(p.next_at - p.last_attempt.unwrap(), ACTIVE_SECONDS * 8.);
        p.failure(now, ACTIVE_SECONDS, Some(3600), false);
        assert!(!p.due(now + 3599., ACTIVE_SECONDS));
    }
    #[test]
    fn errors_back_off_and_success_restores_normal_cadence() {
        let mut p = PollState::default();
        p.failure(0., ACTIVE_SECONDS, None, false);
        assert!(!p.due(59., ACTIVE_SECONDS));
        assert!(p.due(60., ACTIVE_SECONDS));
        p.failure(60., ACTIVE_SECONDS, None, false);
        assert!(!p.due(179., ACTIVE_SECONDS));
        p.success(180., ACTIVE_SECONDS);
        assert!(p.due(210., ACTIVE_SECONDS));
    }
    #[test]
    fn a_reading_outlives_five_failed_refreshes() {
        let mut p = PollState::default();
        p.success(0., ACTIVE_SECONDS);
        for _ in 0..5 {
            let now = p.next_at;
            p.failure(now, ACTIVE_SECONDS, None, false);
        }
        assert!(p.next_at <= SHOW_SECONDS as f32);
    }
    #[test]
    fn authentication_failure_does_not_cause_a_retry_loop() {
        let mut p = PollState::default();
        p.failure(0., ACTIVE_SECONDS, None, true);
        assert!(!p.due(899., ACTIVE_SECONDS));
        assert!(p.due(900., ACTIVE_SECONDS));
    }
}
