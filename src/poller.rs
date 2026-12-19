//! 取得のスレッド。サービスごとに取得の時期を判定して取得し、状態を共有する。
//! UI のスレッドは `Poller::snapshot` で状態のコピーを読む（取得の終わりを待たない）。

use std::sync::{Arc, Mutex, mpsc};
use std::thread;
use std::time::Duration;

use crate::state::{Activity, Outcome, ServiceState};

/// 取得の時期を判定する間隔。
pub const TICK: Duration = Duration::from_secs(30);

/// 使用量の取得元。`now` は今の時刻（UNIX 時間の秒）。
pub trait Source: Send {
    fn fetch(&mut self, now: i64) -> Outcome;
}

/// 取得のスレッドに渡す、サービスと取得元の並び（この順に判定・取得する）。
pub type Sources = Vec<(ServiceId, Box<dyn Source>)>;

/// 取得のスレッドと UI のスレッドが共有する、サービスごとの状態（`Sources` と同じ順）。
type Shared = Arc<Mutex<Vec<(ServiceId, ServiceState)>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceId {
    Claude,
    Codex,
    Muse,
}

/// 取得のスレッドが使う、外の世界とのつなぎ。
pub struct Environment {
    /// 今の時刻。
    pub clock: Box<dyn Fn() -> i64 + Send>,
    /// 今の操作の様子。
    pub activity: Box<dyn Fn() -> Activity + Send>,
    /// 状態が変わった後に呼ぶ（UI のスレッドへ知らせる）。取得のスレッドで呼ばれる。
    pub on_change: Box<dyn Fn() + Send>,
    /// 取得の時期を判定する間隔。
    pub tick: Duration,
    /// 決まった取得の間隔（秒）。`None` なら操作の様子から決める（模擬の取得で間隔を縮めるときに使う）。
    pub fixed_interval_secs: Option<i64>,
}

/// 取得の時期を判定する間隔。決まった取得の間隔があれば、その半分（1秒以上）と `TICK` の短いほう。
pub fn tick_for(fixed_interval_secs: Option<i64>) -> Duration {
    match fixed_interval_secs {
        Some(secs) => TICK.min(Duration::from_secs((secs / 2).max(1) as u64)),
        None => TICK,
    }
}

/// 取得のスレッドへの依頼。
enum Request {
    /// 取得の間隔によらず、今すぐ取得する（429 の待ちは守る）。
    Refresh,
    Stop,
}

pub struct Poller {
    shared: Shared,
    requests: mpsc::Sender<Request>,
}

impl Poller {
    /// 取得のスレッドを始める。`sources` の順に判定・取得する。
    pub fn start(sources: Sources, env: Environment) -> Poller {
        let shared = Arc::new(Mutex::new(sources.iter().map(|(id, _)| (*id, ServiceState::default())).collect()));
        let (requests, received) = mpsc::channel();
        let thread_shared = Arc::clone(&shared);
        thread::spawn(move || run(sources, env, thread_shared, received));
        Poller { shared, requests }
    }

    /// 取得の間隔によらず、全てのサービスを今すぐ取得するよう頼む（待たない）。429 の待ちの間のサービスは取得しない。
    /// 取得の途中なら、今の1巡が終わってから取得する。
    pub fn refresh(&self) {
        let _ = self.requests.send(Request::Refresh);
    }

    /// 今の状態のコピー。
    pub fn snapshot(&self) -> Vec<(ServiceId, ServiceState)> {
        lock(&self.shared).clone()
    }
}

impl Drop for Poller {
    /// 止める依頼だけを送り、取得の途中なら終わりを待たない（スレッドは取得を終えてから止まる）。
    fn drop(&mut self) {
        let _ = self.requests.send(Request::Stop);
    }
}

/// ポイズニングされていても中身を使う（取得のスレッドが途中でパニックしても、それまでの状態は読める）。
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn run(mut sources: Sources, env: Environment, shared: Shared, received: mpsc::Receiver<Request>) {
    // 今すぐ取得する1巡か（`Request::Refresh` を受けた次の1巡）。
    let mut refresh = false;
    loop {
        let this_pass_refreshes = std::mem::take(&mut refresh);
        for (index, (_, source)) in sources.iter_mut().enumerate() {
            let now = (env.clock)();
            let current = lock(&shared)[index].1.clone();
            let interval = if this_pass_refreshes {
                0
            } else {
                env.fixed_interval_secs.unwrap_or_else(|| (env.activity)().interval_secs())
            };
            if !current.is_due(now, interval) {
                continue;
            }
            // 取得の間は共有の状態をロックしない。
            let outcome = source.fetch(now);
            let next = current.apply(now, outcome);
            lock(&shared)[index].1 = next;
            (env.on_change)();
            match drain(&received, refresh) {
                Some(requested) => refresh = requested,
                None => return,
            }
        }
        if refresh {
            continue;
        }
        let requested = match received.recv_timeout(env.tick) {
            Ok(Request::Refresh) => true,
            Err(mpsc::RecvTimeoutError::Timeout) => false,
            Ok(Request::Stop) | Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        match drain(&received, requested) {
            Some(requested) => refresh = requested,
            None => return,
        }
    }
}

/// 届いている依頼を全て読む。止める依頼があるか送り手が無くなっていれば `None`（今すぐ取得する依頼より優先する）。
/// そうでなければ、`refresh` か、今すぐ取得する依頼が1つでもあったか（いくつあっても1巡にまとめる）。
fn drain(received: &mpsc::Receiver<Request>, mut refresh: bool) -> Option<bool> {
    loop {
        match received.try_recv() {
            Ok(Request::Refresh) => refresh = true,
            Err(mpsc::TryRecvError::Empty) => return Some(refresh),
            Ok(Request::Stop) | Err(mpsc::TryRecvError::Disconnected) => return None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::state::Status;
    use crate::usage::Usage;
    use std::sync::atomic::{AtomicI64, Ordering};
    use std::time::Instant;

    struct Counting {
        calls: Arc<Mutex<Vec<i64>>>,
        /// 取得の中で待つ（`snapshot` が待たされないかを見る）。
        hold: Option<mpsc::Receiver<()>>,
    }

    impl Source for Counting {
        fn fetch(&mut self, now: i64) -> Outcome {
            if let Some(hold) = &self.hold {
                let _ = hold.recv_timeout(Duration::from_secs(10));
            }
            lock(&self.calls).push(now);
            Outcome::Fetched(Usage::default())
        }
    }

    fn env(clock: Arc<AtomicI64>, changes: mpsc::Sender<()>) -> Environment {
        Environment {
            clock: Box::new(move || clock.load(Ordering::SeqCst)),
            activity: Box::new(Activity::default),
            on_change: Box::new(move || {
                let _ = changes.send(());
            }),
            tick: Duration::from_millis(10),
            fixed_interval_secs: None,
        }
    }

    #[test]
    fn tick_follows_fixed_interval() {
        assert_eq!(tick_for(None), TICK);
        assert_eq!(tick_for(Some(5)), Duration::from_secs(2));
        assert_eq!(tick_for(Some(10)), Duration::from_secs(5));
        assert_eq!(tick_for(Some(3600)), TICK);
        assert_eq!(tick_for(Some(1)), Duration::from_secs(1));
    }

    #[test]
    fn fixed_interval_overrides_activity() {
        let clock = Arc::new(AtomicI64::new(1000));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (changes, changed) = mpsc::channel();
        let mut environment = env(clock.clone(), changes);
        // 画面ロック中でも、決まった間隔で取得する。
        environment.activity = Box::new(|| Activity { idle_secs: 0, locked: true });
        environment.fixed_interval_secs = Some(10);
        let _poller = Poller::start(
            vec![(ServiceId::Claude, Box::new(Counting { calls: calls.clone(), hold: None }))],
            environment,
        );
        changed.recv_timeout(Duration::from_secs(5)).unwrap();
        clock.store(1010, Ordering::SeqCst);
        changed.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(*lock(&calls), vec![1000, 1010]);
    }

    #[test]
    fn fetches_when_due_and_publishes_state() {
        let clock = Arc::new(AtomicI64::new(1000));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (changes, changed) = mpsc::channel();
        let poller = Poller::start(
            vec![(ServiceId::Claude, Box::new(Counting { calls: calls.clone(), hold: None }))],
            env(clock.clone(), changes),
        );
        changed.recv_timeout(Duration::from_secs(5)).unwrap();
        let snapshot = poller.snapshot();
        assert_eq!(snapshot[0].0, ServiceId::Claude);
        assert_eq!(snapshot[0].1.status, Status::Ok);
        assert_eq!(snapshot[0].1.last.as_ref().unwrap().fetched_at, 1000);

        // 間隔に達するまでは取得しない。
        thread::sleep(Duration::from_millis(100));
        assert_eq!(*lock(&calls), vec![1000]);

        clock.store(1000 + crate::state::ACTIVE_INTERVAL_SECS, Ordering::SeqCst);
        changed.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(*lock(&calls), vec![1000, 1000 + crate::state::ACTIVE_INTERVAL_SECS]);
    }

    #[test]
    fn snapshot_does_not_wait_for_fetch() {
        let clock = Arc::new(AtomicI64::new(0));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (release, hold) = mpsc::channel();
        let (changes, changed) = mpsc::channel();
        let poller = Poller::start(
            vec![(ServiceId::Codex, Box::new(Counting { calls: calls.clone(), hold: Some(hold) }))],
            env(clock, changes),
        );
        thread::sleep(Duration::from_millis(50));
        let started = Instant::now();
        let snapshot = poller.snapshot();
        assert!(started.elapsed() < Duration::from_millis(500));
        assert_eq!(snapshot[0].1.status, Status::Pending);
        release.send(()).unwrap();
        changed.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(poller.snapshot()[0].1.status, Status::Ok);
    }

    /// 毎回同じ結果を返す。
    struct Fixed {
        calls: Arc<Mutex<Vec<i64>>>,
        outcome: Outcome,
    }

    impl Source for Fixed {
        fn fetch(&mut self, now: i64) -> Outcome {
            lock(&self.calls).push(now);
            self.outcome.clone()
        }
    }

    #[test]
    fn refresh_fetches_before_the_interval_but_waits_for_rate_limits() {
        let clock = Arc::new(AtomicI64::new(1000));
        let fetched = Arc::new(Mutex::new(Vec::new()));
        let limited = Arc::new(Mutex::new(Vec::new()));
        let (changes, changed) = mpsc::channel();
        let poller = Poller::start(
            vec![
                (ServiceId::Claude, Box::new(Counting { calls: fetched.clone(), hold: None })),
                (
                    ServiceId::Codex,
                    Box::new(Fixed { calls: limited.clone(), outcome: Outcome::RateLimited { retry_after: Some(60) } }),
                ),
            ],
            env(clock.clone(), changes),
        );
        for _ in 0..2 {
            changed.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        clock.store(1001, Ordering::SeqCst);
        poller.refresh();
        changed.recv_timeout(Duration::from_secs(5)).unwrap();
        thread::sleep(Duration::from_millis(100));
        assert_eq!(*lock(&fetched), vec![1000, 1001]);
        assert_eq!(*lock(&limited), vec![1000]);
        // 待ちが明けた後の今すぐ取得では、取得する。
        clock.store(1060, Ordering::SeqCst);
        poller.refresh();
        for _ in 0..2 {
            changed.recv_timeout(Duration::from_secs(5)).unwrap();
        }
        assert_eq!(*lock(&limited), vec![1000, 1060]);
    }

    /// 取得を始めた回数を数え、`hold` に1つ届くまで取得を終えない。
    struct Gated {
        started: Arc<Mutex<u32>>,
        hold: mpsc::Receiver<()>,
    }

    impl Source for Gated {
        fn fetch(&mut self, _now: i64) -> Outcome {
            *lock(&self.started) += 1;
            let _ = self.hold.recv_timeout(Duration::from_secs(10));
            Outcome::Fetched(Usage::default())
        }
    }

    /// `started` が `count` になるまで待つ。
    fn wait_until_started(started: &Mutex<u32>, count: u32) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while *lock(started) < count {
            assert!(Instant::now() < deadline, "fetch did not start");
            thread::sleep(Duration::from_millis(5));
        }
    }

    /// 取得のスレッドが終わる（`on_change` の送り手を捨てる）まで待つ。
    fn wait_until_stopped(changed: &mpsc::Receiver<()>) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !matches!(changed.recv_timeout(Duration::from_millis(50)), Err(mpsc::RecvTimeoutError::Disconnected)) {
            assert!(Instant::now() < deadline, "the thread did not stop");
        }
    }

    #[test]
    fn refreshes_requested_during_a_fetch_make_one_pass() {
        let started = Arc::new(Mutex::new(0));
        let (release, hold) = mpsc::channel();
        let (changes, changed) = mpsc::channel();
        let poller = Poller::start(
            vec![(ServiceId::Claude, Box::new(Gated { started: started.clone(), hold }))],
            env(Arc::new(AtomicI64::new(1000)), changes),
        );
        // 最初の取得の途中に、今すぐ取得する依頼が2つ届く。
        wait_until_started(&started, 1);
        poller.refresh();
        poller.refresh();
        release.send(()).unwrap();
        wait_until_started(&started, 2);
        // 3回目の取得が始まっても待たされないよう、先に通しておく。
        release.send(()).unwrap();
        release.send(()).unwrap();
        drop(poller);
        wait_until_stopped(&changed);
        assert_eq!(*lock(&started), 2);
    }

    #[test]
    fn stop_after_refresh_is_not_delayed_by_the_next_service() {
        let started = Arc::new(Mutex::new(0));
        let codex = Arc::new(Mutex::new(Vec::new()));
        let (release, hold) = mpsc::channel();
        let (changes, changed) = mpsc::channel();
        let poller = Poller::start(
            vec![
                (ServiceId::Claude, Box::new(Gated { started: started.clone(), hold })),
                (ServiceId::Codex, Box::new(Counting { calls: codex.clone(), hold: None })),
            ],
            env(Arc::new(AtomicI64::new(1000)), changes),
        );
        // Claude の取得の途中に、今すぐ取得と止める依頼が続けて届く。
        wait_until_started(&started, 1);
        poller.refresh();
        drop(poller);
        release.send(()).unwrap();
        wait_until_stopped(&changed);
        assert!(lock(&codex).is_empty());
    }

    #[test]
    fn drop_stops_the_thread() {
        let clock = Arc::new(AtomicI64::new(0));
        let calls = Arc::new(Mutex::new(Vec::new()));
        let (changes, changed) = mpsc::channel();
        let poller = Poller::start(
            vec![(ServiceId::Claude, Box::new(Counting { calls: calls.clone(), hold: None }))],
            env(clock.clone(), changes),
        );
        changed.recv_timeout(Duration::from_secs(5)).unwrap();
        drop(poller);
        // 止めた後は、時期が来ても取得しない。
        clock.store(1_000_000, Ordering::SeqCst);
        thread::sleep(Duration::from_millis(100));
        assert_eq!(lock(&calls).len(), 1);
    }
}
