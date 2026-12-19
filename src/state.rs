//! サービスごとの取得の状態と、次に取得する時期の判定。どちらも今の時刻を引数で受け、I/O をしない。

use crate::usage::Usage;

/// 429 のときに従う待ち時間の上限（秒）。
pub const MAX_RETRY_AFTER_SECS: u64 = 3600;
/// 通常の取得の間隔（秒）。
pub const ACTIVE_INTERVAL_SECS: i64 = 5 * 60;
/// 操作のない間・ロック中の取得の間隔（秒）。
pub const IDLE_INTERVAL_SECS: i64 = 30 * 60;
/// 操作がこの時間（秒）以上ないと、操作のない間とみなす。
pub const IDLE_THRESHOLD_SECS: u64 = 15 * 60;

/// 1回の取得の結果。
#[derive(Debug, Clone, PartialEq)]
pub enum Outcome {
    Fetched(Usage),
    /// 429。`retry_after` はサーバーが返した秒数（読めなければ `None`）。
    RateLimited {
        retry_after: Option<u64>,
    },
    /// トークンの期限切れで、まだ更新を試せる（次の機会を待っている）。
    Expired,
    /// ログインし直すまで取得できない（資格情報が無い、トークンを更新できない、サービスがログインを求めた）。
    NeedsLogin,
    /// ログインしているが、使用量の枠のあるプラン（サブスクリプション）が無い。
    NoPlan,
    Failed(Failure),
}

/// 取得の失敗の種類。表示の文言は種類から選び、`detail` はログ用。
#[derive(Debug, Clone, PartialEq)]
pub struct Failure {
    pub kind: FailureKind,
    pub detail: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FailureKind {
    /// Claude Code・Codex・Muse Code が見つからない。
    NotInstalled,
    /// 接続できない・時間切れ。
    Network,
    /// サーバー・相手のプロセスがエラーを返した。
    Server,
    /// 応答の形が読めない。
    Protocol,
}

impl Failure {
    pub fn new(kind: FailureKind, detail: impl Into<String>) -> Self {
        Self { kind, detail: detail.into() }
    }
}

/// 今の状態。
#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    /// まだ1回も取得していない。
    Pending,
    Ok,
    /// 429 の制限中。`until` まで問い合わせない（`None` は通常の間隔で次を試す）。
    RateLimited {
        until: Option<i64>,
    },
    Expired,
    NeedsLogin,
    NoPlan,
    Failed(Failure),
}

/// 最後に取れた使用量と、取れた時刻。
#[derive(Debug, Clone, PartialEq)]
pub struct Reading {
    pub usage: Usage,
    pub fetched_at: i64,
}

/// 1つのサービスの状態。値を変える操作は新しい値を返す。
#[derive(Debug, Clone, PartialEq)]
pub struct ServiceState {
    /// 最後に取れた値。失敗が続いても消さない（表示は「HH:MM 時点」と添えて続ける）。
    pub last: Option<Reading>,
    pub status: Status,
    /// 最後に取得を試みた時刻。
    pub last_attempt: Option<i64>,
}

impl Default for ServiceState {
    fn default() -> Self {
        Self { last: None, status: Status::Pending, last_attempt: None }
    }
}

impl ServiceState {
    /// `now` に試みた取得の結果を反映した状態を返す。
    pub fn apply(&self, now: i64, outcome: Outcome) -> ServiceState {
        let mut last = self.last.clone();
        let status = match outcome {
            Outcome::Fetched(usage) => {
                last = Some(Reading { usage, fetched_at: now });
                Status::Ok
            }
            Outcome::RateLimited { retry_after } => Status::RateLimited {
                until: retry_after.map(|secs| now.saturating_add(secs.min(MAX_RETRY_AFTER_SECS) as i64)),
            },
            Outcome::Expired => Status::Expired,
            Outcome::NeedsLogin => Status::NeedsLogin,
            Outcome::NoPlan => Status::NoPlan,
            Outcome::Failed(failure) => Status::Failed(failure),
        };
        ServiceState { last, status, last_attempt: Some(now) }
    }

    /// `now` に取得すべきか。`interval_secs` は取得の間隔（秒。ふだんは `Activity::interval_secs` で決める）。
    pub fn is_due(&self, now: i64, interval_secs: i64) -> bool {
        if let Status::RateLimited { until: Some(until) } = self.status
            && now < until
        {
            return false;
        }
        let Some(last_attempt) = self.last_attempt else {
            return true;
        };
        now.saturating_sub(last_attempt) >= interval_secs
    }
}

/// ユーザーの操作の様子。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Activity {
    /// 最後の入力からの秒数。
    pub idle_secs: u64,
    pub locked: bool,
}

impl Activity {
    /// この様子のときの取得の間隔（秒）。
    pub fn interval_secs(self) -> i64 {
        if self.locked || self.idle_secs >= IDLE_THRESHOLD_SECS { IDLE_INTERVAL_SECS } else { ACTIVE_INTERVAL_SECS }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usage::Window;

    fn usage(percent: f64) -> Usage {
        Usage { five_hour: Some(Window { percent, resets_at: None }), ..Usage::default() }
    }

    const ACTIVE: Activity = Activity { idle_secs: 0, locked: false };

    #[test]
    fn fetched_replaces_reading() {
        let state = ServiceState::default().apply(100, Outcome::Fetched(usage(10.0)));
        assert_eq!(state.status, Status::Ok);
        assert_eq!(state.last, Some(Reading { usage: usage(10.0), fetched_at: 100 }));
        assert_eq!(state.last_attempt, Some(100));
    }

    #[test]
    fn failures_keep_last_reading() {
        let ok = ServiceState::default().apply(100, Outcome::Fetched(usage(10.0)));
        for outcome in [
            Outcome::RateLimited { retry_after: Some(60) },
            Outcome::Expired,
            Outcome::NeedsLogin,
            Outcome::NoPlan,
            Outcome::Failed(Failure::new(FailureKind::Network, "timeout")),
        ] {
            let next = ok.apply(400, outcome);
            assert_eq!(next.last, ok.last);
            assert_eq!(next.last_attempt, Some(400));
            assert_ne!(next.status, Status::Ok);
        }
        // 元の値は変わらない。
        assert_eq!(ok.status, Status::Ok);
    }

    #[test]
    fn fixed_interval_ignores_activity_but_not_rate_limit() {
        let state = ServiceState::default().apply(1000, Outcome::Fetched(usage(10.0)));
        assert!(!state.is_due(1009, 10));
        assert!(state.is_due(1010, 10));
        let limited = ServiceState::default().apply(1000, Outcome::RateLimited { retry_after: Some(60) });
        assert!(!limited.is_due(1059, 10));
        assert!(limited.is_due(1060, 10));
    }

    #[test]
    fn retry_after_is_capped_at_one_hour() {
        let state = ServiceState::default().apply(1000, Outcome::RateLimited { retry_after: Some(7200) });
        assert_eq!(state.status, Status::RateLimited { until: Some(1000 + 3600) });
        let state = ServiceState::default().apply(1000, Outcome::RateLimited { retry_after: Some(3600) });
        assert_eq!(state.status, Status::RateLimited { until: Some(1000 + 3600) });
        let state = ServiceState::default().apply(1000, Outcome::RateLimited { retry_after: Some(0) });
        assert_eq!(state.status, Status::RateLimited { until: Some(1000) });
    }

    #[test]
    fn first_fetch_is_due_immediately() {
        assert!(ServiceState::default().is_due(0, ACTIVE.interval_secs()));
        assert!(ServiceState::default().is_due(0, Activity { idle_secs: 99_999, locked: true }.interval_secs()));
    }

    #[test]
    fn active_interval_boundary() {
        let state = ServiceState::default().apply(1000, Outcome::Fetched(usage(1.0)));
        assert!(!state.is_due(1000 + ACTIVE_INTERVAL_SECS - 1, ACTIVE.interval_secs()));
        assert!(state.is_due(1000 + ACTIVE_INTERVAL_SECS, ACTIVE.interval_secs()));
    }

    #[test]
    fn idle_and_locked_extend_interval() {
        let state = ServiceState::default().apply(1000, Outcome::Fetched(usage(1.0)));
        let idle = Activity { idle_secs: IDLE_THRESHOLD_SECS, locked: false };
        let almost_idle = Activity { idle_secs: IDLE_THRESHOLD_SECS - 1, locked: false };
        let locked = Activity { idle_secs: 0, locked: true };
        assert!(state.is_due(1000 + ACTIVE_INTERVAL_SECS, almost_idle.interval_secs()));
        assert!(!state.is_due(1000 + ACTIVE_INTERVAL_SECS, idle.interval_secs()));
        assert!(!state.is_due(1000 + IDLE_INTERVAL_SECS - 1, locked.interval_secs()));
        assert!(state.is_due(1000 + IDLE_INTERVAL_SECS, idle.interval_secs()));
        assert!(state.is_due(1000 + IDLE_INTERVAL_SECS, locked.interval_secs()));
        // 戻ったら、通常の間隔を過ぎていればすぐ取得する。
        assert!(state.is_due(1000 + ACTIVE_INTERVAL_SECS + 1, ACTIVE.interval_secs()));
    }

    #[test]
    fn rate_limit_blocks_until_deadline() {
        let state = ServiceState::default().apply(1000, Outcome::RateLimited { retry_after: Some(1800) });
        assert!(!state.is_due(1000 + 1799, ACTIVE.interval_secs()));
        assert!(state.is_due(1000 + 1800, ACTIVE.interval_secs()));
    }

    #[test]
    fn rate_limit_without_retry_after_uses_normal_interval() {
        let state = ServiceState::default().apply(1000, Outcome::RateLimited { retry_after: None });
        assert!(!state.is_due(1000 + ACTIVE_INTERVAL_SECS - 1, ACTIVE.interval_secs()));
        assert!(state.is_due(1000 + ACTIVE_INTERVAL_SECS, ACTIVE.interval_secs()));
    }
}
