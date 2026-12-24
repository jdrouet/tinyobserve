use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::{Error, PartitionStore, QueryError, Signal, day_name, day_of};

/// Usage of the disk that holds the data, in bytes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DiskUsage {
    /// Bytes in use.
    pub used_bytes: u64,
    /// Bytes an unprivileged writer can still use.
    pub available_bytes: u64,
}

impl DiskUsage {
    /// Exactly at the cap is not above. An empty total counts as above, so the gate fails closed.
    fn above(&self, cap_percent: u8) -> bool {
        let total = u128::from(self.used_bytes) + u128::from(self.available_bytes);
        total == 0 || u128::from(self.used_bytes) * 100 > u128::from(cap_percent) * total
    }

    /// The fraction `above` compares, as a percent. `None` when the total is empty.
    fn used_percent(&self) -> Option<f64> {
        let total = u128::from(self.used_bytes) + u128::from(self.available_bytes);
        (total != 0).then(|| (u128::from(self.used_bytes) * 100) as f64 / total as f64)
    }
}

/// Measures the disk that holds the stored telemetry.
pub trait DiskSpace: Send + Sync {
    /// Current usage; errors when it cannot be measured.
    fn usage(&self) -> impl Future<Output = Result<DiskUsage, Error>> + Send;
}

/// Bytes of stored telemetry per signal, in `Signal::ALL` order, sidecar files included.
pub trait StoredSize: Send + Sync {
    /// Current sizes; errors when they cannot be measured.
    fn stored_bytes(&self) -> impl Future<Output = Result<[u64; 3], QueryError>> + Send;
}

/// Tells ingest whether the disk is full. Starts closed until a measurement is under the cap.
#[derive(Clone, Debug)]
pub struct DiskGate(Arc<Gate>);

/// `used_percent` holds `f64::to_bits`, or `NO_PERCENT` before a successful measurement.
#[derive(Debug)]
struct Gate {
    full: AtomicBool,
    used_percent: AtomicU64,
}

const NO_PERCENT: u64 = u64::MAX;

impl Default for DiskGate {
    fn default() -> Self {
        Self(Arc::new(Gate {
            full: AtomicBool::new(true),
            used_percent: AtomicU64::new(NO_PERCENT),
        }))
    }
}

impl DiskGate {
    /// A gate that starts open, so tests need no measurement first.
    #[cfg(test)]
    #[must_use]
    pub fn open() -> Self {
        Self(Arc::new(Gate {
            full: AtomicBool::new(false),
            used_percent: AtomicU64::new(NO_PERCENT),
        }))
    }

    /// Whether ingest must refuse writes. `true` until a measurement is under the cap.
    #[must_use]
    pub fn is_full(&self) -> bool {
        self.0.full.load(Ordering::SeqCst)
    }

    pub(crate) fn set_full(&self, full: bool) {
        self.0.full.store(full, Ordering::SeqCst);
    }

    /// Used percent of the last successful measurement; `None` before one or after a failure.
    #[must_use]
    pub fn used_percent(&self) -> Option<f64> {
        let bits = self.0.used_percent.load(Ordering::SeqCst);
        (bits != NO_PERCENT).then(|| f64::from_bits(bits))
    }

    pub(crate) fn set_used_percent(&self, percent: Option<f64>) {
        let bits = percent.map_or(NO_PERCENT, f64::to_bits);
        self.0.used_percent.store(bits, Ordering::SeqCst);
    }
}

/// Outcome of one deletion. `Refused` holds the newest stored day, which was the oldest day
/// before today and more than 1 day behind it, so nothing was deleted.
#[derive(Debug, PartialEq, Eq)]
enum DroppedOldest {
    Day(u64),
    Nothing,
    Refused(u64),
}

/// Keeps disk usage under a cap by dropping the oldest days, and drives the `DiskGate`.
pub struct DiskCap<S, D> {
    store: S,
    space: D,
    cap_percent: u8,
    gate: DiskGate,
    // A refusal is logged once, until a day is deleted again.
    refused: AtomicBool,
}

impl<S: PartitionStore, D: DiskSpace> DiskCap<S, D> {
    /// `cap_percent` is the share of used bytes over total bytes above which days are dropped.
    pub fn new(store: S, space: D, cap_percent: u8) -> Self {
        Self {
            store,
            space,
            cap_percent,
            gate: DiskGate::default(),
            refused: AtomicBool::new(false),
        }
    }

    /// Handle on the gate that `enforce` closes and opens.
    pub fn gate(&self) -> DiskGate {
        self.gate.clone()
    }

    async fn measure(&self) -> Result<DiskUsage, Error> {
        let usage = self.space.usage().await;
        self.gate
            .set_used_percent(usage.as_ref().ok().and_then(DiskUsage::used_percent));
        usage
    }

    /// Deletes the oldest days until usage is at or under the cap. The gate closes before the
    /// first deletion and opens only after a measurement at or under the cap.
    pub async fn enforce(&self, now_unix_nano: u64) -> Result<(), Error> {
        if !self.measure().await?.above(self.cap_percent) {
            self.gate.set_full(false);
            return Ok(());
        }
        self.gate.set_full(true);
        while self.drop_logged(now_unix_nano).await? {
            if !self.measure().await?.above(self.cap_percent) {
                self.gate.set_full(false);
                return Ok(());
            }
        }
        Ok(())
    }

    /// `drop_oldest` with its log lines; `false` when nothing was deleted.
    async fn drop_logged(&self, now_unix_nano: u64) -> Result<bool, Error> {
        match self.drop_oldest(now_unix_nano).await {
            Ok(DroppedOldest::Day(day)) => {
                self.refused.store(false, Ordering::SeqCst);
                eprintln!("disk cap deleted {}", day_name(day));
                Ok(true)
            }
            Ok(DroppedOldest::Nothing) => Ok(false),
            Ok(DroppedOldest::Refused(day)) => {
                if !self.refused.swap(true, Ordering::SeqCst) {
                    eprintln!(
                        "disk cap refused for {}: it is the newest stored day and more than 1 day behind today, check the clock",
                        day_name(day)
                    );
                }
                Ok(false)
            }
            Err(err) => {
                if let Error::WriteFailed(cause) = &err {
                    eprintln!("disk cap failed: {cause}");
                }
                Err(err)
            }
        }
    }

    /// Deletes the oldest day before today across all signals, from every signal that has it.
    /// Refuses when that day is the newest stored day and more than 1 day behind today, which
    /// points at a wrong clock.
    async fn drop_oldest(&self, now_unix_nano: u64) -> Result<DroppedOldest, Error> {
        let today = day_of(now_unix_nano);
        let mut stored = Vec::new();
        for signal in Signal::ALL {
            let days = self.store.stored_days(signal).await?;
            stored.extend(days.into_iter().map(|stored| (signal, stored)));
        }
        stored.retain(|(_, stored)| stored.day <= today);
        let Some(oldest) = stored
            .iter()
            .map(|(_, stored)| stored.day)
            .filter(|day| *day < today)
            .min()
        else {
            return Ok(DroppedOldest::Nothing);
        };
        let newest = stored
            .iter()
            .filter(|(_, stored)| stored.has_main)
            .map(|(_, stored)| stored.day)
            .max();
        if newest == Some(oldest) && today - oldest > 1 {
            return Ok(DroppedOldest::Refused(oldest));
        }

        for (signal, stored) in &stored {
            if stored.day == oldest {
                self.store.drop_day(*signal, oldest).await?;
            }
        }
        Ok(DroppedOldest::Day(oldest))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StoredDay;
    use crate::test_support::{Days, poll_ready};
    use std::collections::VecDeque;
    use std::sync::Mutex;

    fn usage(used: u64, available: u64) -> Result<DiskUsage, Error> {
        Ok(DiskUsage {
            used_bytes: used,
            available_bytes: available,
        })
    }

    fn above(used: u64, available: u64, cap: u8) -> bool {
        DiskUsage {
            used_bytes: used,
            available_bytes: available,
        }
        .above(cap)
    }

    const DAY: u64 = 86_400_000_000_000;
    const OVER: (u64, u64) = (90, 10);
    const UNDER: (u64, u64) = (50, 50);

    struct Space(Mutex<VecDeque<Result<DiskUsage, Error>>>);

    impl DiskSpace for Space {
        fn usage(&self) -> impl Future<Output = Result<DiskUsage, Error>> + Send {
            std::future::ready(
                self.0
                    .lock()
                    .unwrap()
                    .pop_front()
                    .expect("unexpected usage"),
            )
        }
    }

    #[derive(Default)]
    struct Store {
        drops: Mutex<VecDeque<Result<bool, Error>>>,
        calls: Mutex<usize>,
        gate: Mutex<Option<DiskGate>>,
    }

    /// `drops` scripts one deletion attempt each: a day to delete, none left, or a failure.
    impl PartitionStore for Store {
        fn stored_days(
            &self,
            signal: Signal,
        ) -> impl Future<Output = Result<Vec<StoredDay>, Error>> + Send {
            std::future::ready(if signal == Signal::Logs {
                *self.calls.lock().unwrap() += 1;
                let drop = self.drops.lock().unwrap().pop_front();
                drop.expect("unexpected drop").map(|old| {
                    let day = StoredDay {
                        day: 9,
                        has_main: true,
                    };
                    old.then_some(day).into_iter().collect()
                })
            } else {
                Ok(Vec::new())
            })
        }

        fn drop_day(
            &self,
            _signal: Signal,
            _day: u64,
        ) -> impl Future<Output = Result<(), Error>> + Send {
            let gate = self.gate.lock().unwrap();
            assert!(
                gate.as_ref().unwrap().is_full(),
                "gate open during deletion"
            );
            std::future::ready(Ok(()))
        }
    }

    fn cap(
        measures: Vec<Result<DiskUsage, Error>>,
        drops: Vec<Result<bool, Error>>,
    ) -> DiskCap<Store, Space> {
        let store = Store {
            drops: Mutex::new(drops.into()),
            ..Store::default()
        };
        let cap = DiskCap::new(store, Space(Mutex::new(measures.into())), 80);
        *cap.store.gate.lock().unwrap() = Some(cap.gate());
        cap
    }

    fn enforce(cap: &DiskCap<Store, Space>) -> Result<(), Error> {
        poll_ready(cap.enforce(10 * DAY))
    }

    fn calls(cap: &DiskCap<Store, Space>) -> usize {
        *cap.store.calls.lock().unwrap()
    }

    #[test]
    fn gate_starts_closed() {
        assert!(DiskGate::default().is_full());
        assert!(!DiskGate::open().is_full());
        assert!(cap(vec![], vec![]).gate().is_full());
    }

    #[test]
    fn under_cap_opens_the_gate_and_drops_nothing() {
        let cap = cap(vec![usage(UNDER.0, UNDER.1)], vec![]);
        enforce(&cap).unwrap();
        assert!(!cap.gate().is_full());
        assert_eq!(calls(&cap), 0);
    }

    #[test]
    fn exactly_at_the_cap_is_not_above() {
        assert!(!above(80, 20, 80));
        assert!(above(81, 19, 80));
        let cap = cap(vec![usage(80, 20)], vec![]);
        enforce(&cap).unwrap();
        assert!(!cap.gate().is_full());
        assert_eq!(calls(&cap), 0);
    }

    #[test]
    fn above_then_under_after_one_drop() {
        let cap = cap(
            vec![usage(OVER.0, OVER.1), usage(UNDER.0, UNDER.1)],
            vec![Ok(true)],
        );
        enforce(&cap).unwrap();
        assert_eq!(calls(&cap), 1);
        assert!(!cap.gate().is_full());
    }

    #[test]
    fn keeps_dropping_while_above() {
        let cap = cap(
            vec![usage(90, 10), usage(85, 15), usage(50, 50)],
            vec![Ok(true), Ok(true)],
        );
        enforce(&cap).unwrap();
        assert_eq!(calls(&cap), 2);
        assert!(!cap.gate().is_full());
    }

    #[test]
    fn above_with_nothing_left_keeps_the_gate_closed() {
        let cap = cap(vec![usage(OVER.0, OVER.1)], vec![Ok(false)]);
        enforce(&cap).unwrap();
        assert!(cap.gate().is_full());
    }

    #[test]
    fn later_pass_under_cap_resumes() {
        let cap = cap(
            vec![usage(OVER.0, OVER.1), usage(UNDER.0, UNDER.1)],
            vec![Ok(false)],
        );
        enforce(&cap).unwrap();
        assert!(cap.gate().is_full());
        enforce(&cap).unwrap();
        assert!(!cap.gate().is_full());
    }

    #[test]
    fn usage_error_at_bootstrap_leaves_the_gate_closed() {
        let cap = cap(vec![Err(Error::StorageUnavailable)], vec![]);
        assert!(enforce(&cap).is_err());
        assert!(cap.gate().is_full());
    }

    #[test]
    fn usage_error_while_open_leaves_it_open() {
        let cap = cap(
            vec![usage(UNDER.0, UNDER.1), Err(Error::StorageUnavailable)],
            vec![],
        );
        enforce(&cap).unwrap();
        assert!(enforce(&cap).is_err());
        assert!(!cap.gate().is_full());
    }

    #[test]
    fn usage_error_after_a_drop_keeps_the_gate_closed() {
        let cap = cap(
            vec![usage(OVER.0, OVER.1), Err(Error::StorageUnavailable)],
            vec![Ok(true)],
        );
        assert!(enforce(&cap).is_err());
        assert!(cap.gate().is_full());
    }

    #[test]
    fn drop_error_closes_the_gate_and_is_returned() {
        let cap = cap(
            vec![usage(UNDER.0, UNDER.1), usage(OVER.0, OVER.1)],
            vec![Err(Error::WriteFailed("boom".into()))],
        );
        enforce(&cap).unwrap();
        assert!(!cap.gate().is_full());
        assert!(matches!(enforce(&cap), Err(Error::WriteFailed(_))));
        assert!(cap.gate().is_full());
    }

    #[test]
    fn zero_total_counts_as_above() {
        assert!(above(0, 0, 80));
        let cap = cap(vec![usage(0, 0)], vec![Ok(false)]);
        enforce(&cap).unwrap();
        assert!(cap.gate().is_full());
    }

    #[test]
    fn used_percent_is_the_fraction_above_compares() {
        let percent = |used, available| {
            DiskUsage {
                used_bytes: used,
                available_bytes: available,
            }
            .used_percent()
        };
        assert_eq!(percent(80, 20), Some(80.0));
        assert_eq!(percent(0, 0), None);
        assert!(percent(81, 19).unwrap() > 80.0 && above(81, 19, 80));
    }

    #[test]
    fn used_percent_is_none_before_a_measurement() {
        assert_eq!(cap(vec![], vec![]).gate().used_percent(), None);
        assert_eq!(DiskGate::open().used_percent(), None);
    }

    #[test]
    fn used_percent_follows_every_measurement_in_a_pass() {
        let cap = cap(
            vec![usage(90, 10), usage(85, 15), usage(50, 50)],
            vec![Ok(true), Ok(true)],
        );
        enforce(&cap).unwrap();
        assert_eq!(cap.gate().used_percent(), Some(50.0));
    }

    #[test]
    fn failed_measurement_after_a_deletion_leaves_no_percent() {
        let cap = cap(
            vec![usage(OVER.0, OVER.1), Err(Error::StorageUnavailable)],
            vec![Ok(true)],
        );
        assert!(enforce(&cap).is_err());
        assert_eq!(cap.gate().used_percent(), None);
        assert!(cap.gate().is_full());
    }

    #[test]
    fn failed_measurement_clears_the_percent_but_not_the_gate() {
        let cap = cap(
            vec![usage(UNDER.0, UNDER.1), Err(Error::StorageUnavailable)],
            vec![],
        );
        enforce(&cap).unwrap();
        assert_eq!(cap.gate().used_percent(), Some(50.0));
        assert!(enforce(&cap).is_err());
        assert_eq!(cap.gate().used_percent(), None);
        assert!(!cap.gate().is_full());
    }

    #[test]
    fn huge_values_do_not_overflow() {
        assert!(above(u64::MAX, 1, 99));
    }

    fn drop_oldest(store: &Days, now: u64) -> DroppedOldest {
        let cap = DiskCap::new(store, Space(Mutex::default()), 80);
        poll_ready(cap.drop_oldest(now)).unwrap()
    }

    #[test]
    fn oldest_day_across_signals_goes_first() {
        let store = Days::with(&[(Signal::Logs, &[3, 10]), (Signal::Metrics, &[2, 10])]);
        assert_eq!(drop_oldest(&store, 10 * DAY), DroppedOldest::Day(2));
        assert_eq!(store.days(Signal::Metrics), [10]);
        assert_eq!(store.days(Signal::Logs), [3, 10]);
        assert_eq!(drop_oldest(&store, 10 * DAY), DroppedOldest::Day(3));
        assert_eq!(store.days(Signal::Logs), [10]);
    }

    #[test]
    fn same_day_is_removed_from_every_signal() {
        let store = Days::with(&[
            (Signal::Logs, &[2, 5]),
            (Signal::Metrics, &[2, 5]),
            (Signal::Traces, &[5, 10]),
        ]);
        assert_eq!(drop_oldest(&store, 10 * DAY), DroppedOldest::Day(2));
        assert_eq!(store.days(Signal::Logs), [5]);
        assert_eq!(store.days(Signal::Metrics), [5]);
        assert_eq!(store.days(Signal::Traces), [5, 10]);
        assert_eq!(drop_oldest(&store, 10 * DAY), DroppedOldest::Day(5));
        assert!(store.days(Signal::Logs).is_empty());
        assert!(store.days(Signal::Metrics).is_empty());
        assert_eq!(store.days(Signal::Traces), [10]);
    }

    #[test]
    fn today_and_later_days_are_never_dropped() {
        let store = Days::with(&[(Signal::Logs, &[10, 11]), (Signal::Metrics, &[10])]);
        assert_eq!(drop_oldest(&store, 10 * DAY + 5), DroppedOldest::Nothing);
        assert_eq!(store.days(Signal::Logs), [10, 11]);
        assert_eq!(store.days(Signal::Metrics), [10]);
    }

    #[test]
    fn forward_clock_jump_keeps_the_newest_day() {
        let store = Days::with(&[(Signal::Logs, &[8, 9, 10]), (Signal::Metrics, &[9])]);
        let now = 1000 * DAY;
        assert_eq!(drop_oldest(&store, now), DroppedOldest::Day(8));
        assert_eq!(drop_oldest(&store, now), DroppedOldest::Day(9));
        assert_eq!(drop_oldest(&store, now), DroppedOldest::Refused(10));
        assert_eq!(drop_oldest(&store, now), DroppedOldest::Refused(10));
        assert_eq!(store.days(Signal::Logs), [10]);
        assert!(store.days(Signal::Metrics).is_empty());
    }

    #[test]
    fn yesterday_is_deleted_right_after_midnight() {
        let store = Days::with(&[(Signal::Logs, &[3, 9])]);
        let now = 10 * DAY + 5;
        assert_eq!(drop_oldest(&store, now), DroppedOldest::Day(3));
        assert_eq!(drop_oldest(&store, now), DroppedOldest::Day(9));
        assert_eq!(drop_oldest(&store, now), DroppedOldest::Nothing);
        assert!(store.days(Signal::Logs).is_empty());
    }

    #[test]
    fn newest_day_two_days_behind_is_refused() {
        let store = Days::with(&[(Signal::Logs, &[3, 8])]);
        let now = 10 * DAY + 5;
        assert_eq!(drop_oldest(&store, now), DroppedOldest::Day(3));
        assert_eq!(drop_oldest(&store, now), DroppedOldest::Refused(8));
        assert_eq!(store.days(Signal::Logs), [8]);
    }

    #[test]
    fn orphan_only_oldest_day_does_not_count_as_newest() {
        let store = Days::with(&[(Signal::Logs, &[5])]);
        store.sidecars(Signal::Logs, 0);
        let now = 1000 * DAY;
        assert_eq!(drop_oldest(&store, now), DroppedOldest::Day(0));
        assert_eq!(drop_oldest(&store, now), DroppedOldest::Refused(5));
        assert_eq!(store.days(Signal::Logs), [5]);
    }
}
