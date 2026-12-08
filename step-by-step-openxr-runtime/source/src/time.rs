//! The clock behind `XrTime`.
//!
//! `XrTime` counts nanoseconds and never goes backwards. The point it counts from is ours to
//! choose, as long as every time the runtime hands out comes from the same clock. Zero and
//! negative times are not valid, and applications look a little way into the past for poses, so
//! the clock starts one second in rather than at zero.

use std::sync::LazyLock;
use std::time::Instant;

use openxr_sys as xr;

/// One second, in the nanoseconds `XrTime` counts.
///
/// This is the first value the clock reports, which leaves a second of history for anything that
/// looks back in time.
const START_OFFSET: i64 = 1_000_000_000;

static EPOCH: LazyLock<Instant> = LazyLock::new(Instant::now);

/// The current time, in nanoseconds since the runtime's epoch.
pub fn now() -> xr::Time {
    xr::Time::from_nanos(START_OFFSET + EPOCH.elapsed().as_nanos() as i64)
}
