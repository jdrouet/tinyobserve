//! Helpers shared by the unit tests of this crate.

use std::task::{Context, Poll, Waker};

use crate::{AnyValue, KeyValue};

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
