use std::time::Duration;

/// Readable times: `5.seconds()`, `300.milliseconds()`, `2.minutes()`.
pub trait DurationExt {
    /// This many milliseconds.
    fn milliseconds(self) -> Duration;
    /// This many seconds.
    fn seconds(self) -> Duration;
    /// This many minutes.
    fn minutes(self) -> Duration;
}

impl DurationExt for u32 {
    fn milliseconds(self) -> Duration {
        Duration::from_millis(self.into())
    }
    fn seconds(self) -> Duration {
        Duration::from_secs(self.into())
    }
    fn minutes(self) -> Duration {
        Duration::from_secs(u64::from(self) * 60)
    }
}
impl DurationExt for i32 {
    fn milliseconds(self) -> Duration {
        self.unsigned_abs().milliseconds()
    }
    fn seconds(self) -> Duration {
        self.unsigned_abs().seconds()
    }
    fn minutes(self) -> Duration {
        self.unsigned_abs().minutes()
    }
}
