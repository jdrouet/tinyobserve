//! Helpers shared by the unit tests of this crate.

use std::sync::Mutex;
use std::task::{Context, Poll, Waker};

use crate::{AnyValue, Error, KeyValue, PartitionStore, Signal, StoredDay};

pub(crate) fn poll_ready<T>(future: impl Future<Output = T>) -> T {
    let mut future = std::pin::pin!(future);
    let Poll::Ready(result) = future
        .as_mut()
        .poll(&mut Context::from_waker(Waker::noop()))
    else {
        panic!("future did not finish in one poll");
    };
    result
}

pub(crate) fn kv(key: &str, value: AnyValue) -> KeyValue {
    KeyValue {
        key: key.into(),
        value: Some(value),
    }
}

macro_rules! unused_reads {
    () => {
        fn aggregate(
            &self,
            _: $crate::MetricQuery,
        ) -> impl Future<Output = Result<$crate::MetricResult, $crate::QueryError>> + Send {
            std::future::ready(Err($crate::QueryError::StorageUnavailable))
        }

        fn names(
            &self,
            _: u64,
            _: u64,
            _: usize,
        ) -> impl Future<Output = Result<Vec<$crate::MetricName>, $crate::QueryError>> + Send {
            std::future::ready(Err($crate::QueryError::StorageUnavailable))
        }

        fn tags(
            &self,
            _: String,
            _: u64,
            _: u64,
        ) -> impl Future<Output = Result<$crate::MetricTags, $crate::QueryError>> + Send {
            std::future::ready(Err($crate::QueryError::StorageUnavailable))
        }
    };
}

pub(crate) use unused_reads;

/// Stored days in memory.
#[derive(Default)]
pub(crate) struct Days {
    stored: Mutex<Vec<(Signal, StoredDay)>>,
    failing: Mutex<Option<Signal>>,
}

impl Days {
    pub(crate) fn with(days: &[(Signal, &[u64])]) -> Self {
        let stored = days.iter().flat_map(|&(signal, days)| {
            days.iter().map(move |&day| {
                let has_main = true;
                (signal, StoredDay { day, has_main })
            })
        });
        Self {
            stored: Mutex::new(stored.collect()),
            failing: Mutex::default(),
        }
    }

    /// Adds a day with no main file.
    pub(crate) fn sidecars(&self, signal: Signal, day: u64) {
        let has_main = false;
        let mut stored = self.stored.lock().unwrap();
        stored.push((signal, StoredDay { day, has_main }));
    }

    pub(crate) fn fail(&self, signal: Signal) {
        *self.failing.lock().unwrap() = Some(signal);
    }

    pub(crate) fn days(&self, signal: Signal) -> Vec<u64> {
        let stored = self.stored.lock().unwrap();
        let mut days: Vec<u64> = stored
            .iter()
            .filter(|(of, _)| *of == signal)
            .map(|(_, stored)| stored.day)
            .collect();
        days.sort_unstable();
        days
    }
}

impl PartitionStore for &Days {
    fn stored_days(
        &self,
        signal: Signal,
    ) -> impl Future<Output = Result<Vec<StoredDay>, Error>> + Send {
        let stored = self.stored.lock().unwrap();
        let days = stored.iter().filter(|(of, _)| *of == signal);
        std::future::ready(if *self.failing.lock().unwrap() == Some(signal) {
            Err(Error::StorageUnavailable)
        } else {
            Ok(days.map(|(_, stored)| *stored).collect())
        })
    }

    fn drop_day(&self, signal: Signal, day: u64) -> impl Future<Output = Result<(), Error>> + Send {
        let mut stored = self.stored.lock().unwrap();
        stored.retain(|(of, stored)| (*of, stored.day) != (signal, day));
        std::future::ready(Ok(()))
    }
}
