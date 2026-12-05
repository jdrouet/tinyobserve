//! Helpers shared by the unit tests of this crate.

use std::task::{Context, Poll, Waker};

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
