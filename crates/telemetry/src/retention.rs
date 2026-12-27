use serde::Deserialize;

use crate::{Error, PartitionStore, Signal};

const NANOS_PER_DAY: u64 = 86_400_000_000_000;

/// The UTC day of a timestamp, in days since the Unix epoch.
pub(crate) fn day_of(time_unix_nano: u64) -> u64 {
    time_unix_nano / NANOS_PER_DAY
}

/// The `YYYY-MM-DD` name of a day.
#[must_use]
pub fn day_name(days_since_epoch: u64) -> String {
    let (year, month, day) = civil_from_days(days_since_epoch.cast_signed());
    format!("{year:04}-{month:02}-{day:02}")
}

fn civil_from_days(days_since_epoch: i64) -> (i64, i64, i64) {
    let z = days_since_epoch + 719_468;
    let era = z.div_euclid(146_097);
    let day_of_era = z.rem_euclid(146_097);
    let year_of_era =
        (day_of_era - day_of_era / 1460 + day_of_era / 36_524 - day_of_era / 146_096) / 365;
    let day_of_year = day_of_era - (365 * year_of_era + year_of_era / 4 - year_of_era / 100);
    let shifted_month = (5 * day_of_year + 2) / 153;
    let day = day_of_year - (153 * shifted_month + 2) / 5 + 1;
    let month = if shifted_month < 10 {
        shifted_month + 3
    } else {
        shifted_month - 9
    };
    let year = year_of_era + era * 400 + i64::from(month <= 2);
    (year, month, day)
}

/// Retention and disk cap settings of the `telemetry` config section.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    /// Days of logs kept, at least 1.
    pub logs_retention_days: u32,
    /// Days of metrics kept, at least 1.
    pub metrics_retention_days: u32,
    /// Days of traces kept, at least 1.
    pub traces_retention_days: u32,
    /// Disk usage percent above which the oldest days are dropped, from 1 to 99.
    pub disk_cap_percent: u8,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            logs_retention_days: 7,
            metrics_retention_days: 30,
            traces_retention_days: 7,
            disk_cap_percent: 80,
        }
    }
}

impl Config {
    /// Days kept for `signal`.
    #[must_use]
    pub fn retention_days(&self, signal: Signal) -> u32 {
        match signal {
            Signal::Logs => self.logs_retention_days,
            Signal::Metrics => self.metrics_retention_days,
            Signal::Traces => self.traces_retention_days,
        }
    }

    /// Oldest unix nanosecond kept for `signal` at `now_unix_nano`.
    pub(crate) fn cutoff(&self, signal: Signal, now_unix_nano: u64) -> u64 {
        let days = u64::from(self.retention_days(signal).max(1));
        now_unix_nano.saturating_sub(days.saturating_mul(NANOS_PER_DAY))
    }

    /// Errors on a zero retention or a disk cap outside 1 to 99.
    pub fn validate(&self) -> Result<(), ConfigError> {
        for signal in Signal::ALL {
            if self.retention_days(signal) == 0 {
                return Err(ConfigError::ZeroRetention(signal.as_str()));
            }
        }
        if !(1..=99).contains(&self.disk_cap_percent) {
            return Err(ConfigError::DiskCapOutOfRange);
        }
        Ok(())
    }
}

/// A setting that is out of range.
#[derive(Debug, thiserror::Error)]
pub enum ConfigError {
    /// A retention of 0 days; carries the signal name.
    #[error("telemetry.{0}_retention_days must be at least 1")]
    ZeroRetention(&'static str),
    /// The disk cap is not between 1 and 99 percent.
    #[error("telemetry.disk_cap_percent must be between 1 and 99")]
    DiskCapOutOfRange,
}

/// Outcome of one signal's pass. `Refused` means every day had expired, so nothing was deleted.
#[derive(Debug, PartialEq, Eq)]
enum Dropped {
    Days(usize),
    Refused,
}

/// Drops each signal's days older than its retention period.
pub struct Retention<S> {
    store: S,
    config: Config,
}

impl<S: PartitionStore> Retention<S> {
    /// Applies `config` to `store`.
    pub fn new(store: S, config: Config) -> Self {
        Self { store, config }
    }

    /// Tries every signal even after a failure and returns the first error.
    pub async fn run(&self, now_unix_nano: u64) -> Result<(), Error> {
        let mut first = None;
        for signal in Signal::ALL {
            match self.drop_expired(signal, now_unix_nano).await {
                Ok(Dropped::Refused) => eprintln!(
                    "retention refused for {}: every day file is expired, check the clock",
                    signal.as_str()
                ),
                Ok(Dropped::Days(_)) => {}
                Err(err) => {
                    if let Error::WriteFailed(cause) = &err {
                        eprintln!("retention failed for {}: {cause}", signal.as_str());
                    }
                    first.get_or_insert(err);
                }
            }
        }
        first.map_or(Ok(()), Err)
    }

    /// Deletes whole days of `signal` older than the cutoff. Compares day indices only, and
    /// refuses when that would leave no main file, which points at a wrong clock.
    async fn drop_expired(&self, signal: Signal, now_unix_nano: u64) -> Result<Dropped, Error> {
        let today = day_of(now_unix_nano);
        let cut = day_of(self.config.cutoff(signal, now_unix_nano));
        let mut days = self.store.stored_days(signal).await?;
        days.retain(|stored| stored.day <= today);

        let mut expired: Vec<u64> = days.iter().map(|stored| stored.day).collect();
        expired.retain(|day| *day < cut);
        if expired.is_empty() {
            return Ok(Dropped::Days(0));
        }
        let mut mains = days.iter().filter(|stored| stored.has_main);
        if mains.clone().next().is_some() && mains.all(|stored| stored.day < cut) {
            return Ok(Dropped::Refused);
        }

        expired.sort_unstable();
        for day in &expired {
            self.store.drop_day(signal, *day).await?;
        }
        Ok(Dropped::Days(expired.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::{Days, poll_ready};

    const DAY: u64 = NANOS_PER_DAY;

    /// Keeps logs from day `cut` on at `now`.
    fn drop_logs(store: &Days, cut: u64, now: u64) -> Dropped {
        let config = Config {
            logs_retention_days: u32::try_from(day_of(now) - cut).unwrap(),
            ..Config::default()
        };
        let retention = Retention::new(store, config);
        poll_ready(retention.drop_expired(Signal::Logs, now)).unwrap()
    }

    #[test]
    fn cutoffs_follow_each_signal_days() {
        let now = 40 * DAY + 5;
        let cutoffs = Signal::ALL.map(|signal| Config::default().cutoff(signal, now));
        assert_eq!(cutoffs, [33 * DAY + 5, 10 * DAY + 5, 33 * DAY + 5]);
    }

    #[test]
    fn huge_retention_saturates_to_zero() {
        let config = Config {
            logs_retention_days: u32::MAX,
            ..Config::default()
        };
        assert_eq!(config.cutoff(Signal::Logs, 40 * DAY), 0);
    }

    #[test]
    fn zero_days_behaves_like_one() {
        let config = Config {
            logs_retention_days: 0,
            ..Config::default()
        };
        assert_eq!(config.cutoff(Signal::Logs, 40 * DAY), 39 * DAY);
    }

    #[test]
    fn failure_does_not_stop_other_signals() {
        let store = Days::with(&[(Signal::Metrics, &[0, 40]), (Signal::Traces, &[0, 40])]);
        store.fail(Signal::Logs);
        let result = poll_ready(Retention::new(&store, Config::default()).run(40 * DAY));
        assert!(matches!(result, Err(Error::StorageUnavailable)));
        assert_eq!(store.days(Signal::Metrics), [40]);
        assert_eq!(store.days(Signal::Traces), [40]);
    }

    #[test]
    fn drop_boundary_is_the_cutoff_day() {
        let store = Days::with(&[(Signal::Logs, &[0, 1, 2, 3, 4, 5, 10])]);
        assert_eq!(drop_logs(&store, 3, 10 * DAY), Dropped::Days(3));
        assert_eq!(store.days(Signal::Logs), [3, 4, 5, 10]);
        assert_eq!(drop_logs(&store, 3, 11 * DAY - 1), Dropped::Days(0));
        assert_eq!(drop_logs(&store, 4, 10 * DAY), Dropped::Days(1));
        assert_eq!(store.days(Signal::Logs), [4, 5, 10]);
    }

    #[test]
    fn all_expired_is_refused_and_deletes_nothing() {
        let store = Days::with(&[(Signal::Logs, &[0, 1, 2])]);
        store.sidecars(Signal::Logs, 3);
        assert_eq!(drop_logs(&store, 100, 200 * DAY), Dropped::Refused);
        assert_eq!(store.days(Signal::Logs), [0, 1, 2, 3]);
    }

    #[test]
    fn future_stray_does_not_shield_stale_days() {
        let store = Days::with(&[(Signal::Logs, &[0, 1, 500])]);
        assert_eq!(drop_logs(&store, 100, 200 * DAY), Dropped::Refused);
        assert_eq!(store.days(Signal::Logs), [0, 1, 500]);
    }

    #[test]
    fn future_stray_is_never_deleted() {
        let store = Days::with(&[(Signal::Logs, &[0, 1, 200, 500])]);
        assert_eq!(drop_logs(&store, 100, 200 * DAY), Dropped::Days(2));
        assert_eq!(store.days(Signal::Logs), [200, 500]);
    }

    #[test]
    fn orphan_sidecars_are_cleaned_when_other_days_remain() {
        let store = Days::with(&[(Signal::Logs, &[10])]);
        store.sidecars(Signal::Logs, 0);
        assert_eq!(drop_logs(&store, 5, 10 * DAY), Dropped::Days(1));
        assert_eq!(store.days(Signal::Logs), [10]);
    }

    #[test]
    fn orphans_alone_are_cleaned_not_refused() {
        let store = Days::default();
        store.sidecars(Signal::Logs, 0);
        assert_eq!(drop_logs(&store, 5, 10 * DAY), Dropped::Days(1));
        assert!(store.days(Signal::Logs).is_empty());
    }

    #[test]
    fn defaults() {
        let config = Config::default();
        assert_eq!(config.logs_retention_days, 7);
        assert_eq!(config.metrics_retention_days, 30);
        assert_eq!(config.traces_retention_days, 7);
        assert_eq!(config.disk_cap_percent, 80);
        config.validate().unwrap();
    }

    #[test]
    fn days_per_signal() {
        let config = Config::default();
        assert_eq!(config.retention_days(Signal::Logs), 7);
        assert_eq!(config.retention_days(Signal::Metrics), 30);
        assert_eq!(config.retention_days(Signal::Traces), 7);
    }

    #[test]
    fn zero_is_refused_per_signal() {
        for signal in Signal::ALL {
            let mut config = Config::default();
            match signal {
                Signal::Logs => config.logs_retention_days = 0,
                Signal::Metrics => config.metrics_retention_days = 0,
                Signal::Traces => config.traces_retention_days = 0,
            }
            let message = config.validate().unwrap_err().to_string();
            assert!(message.contains(&format!("telemetry.{}_retention_days", signal.as_str())));
        }
    }

    #[test]
    fn disk_cap_outside_1_to_99_is_refused() {
        for percent in [0, 100] {
            let config = Config {
                disk_cap_percent: percent,
                ..Config::default()
            };
            let message = config.validate().unwrap_err().to_string();
            assert!(message.contains("telemetry.disk_cap_percent"));
        }
    }

    #[test]
    fn disk_cap_bounds_are_accepted() {
        for percent in [1, 99] {
            let config = Config {
                disk_cap_percent: percent,
                ..Config::default()
            };
            config.validate().unwrap();
        }
    }
}
