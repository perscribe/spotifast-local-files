//! The clock the queue and the player bar go by.
//!
//! In the app this is [`std::time::Instant`] itself. In tests it is a thin
//! wrapper whose clock a thread can stop and move by hand
//! (`stop`, `advance`), so that the queue simulator runs on simulated
//! time alone: how long the computer takes to run a session, on a busy
//! machine or a quiet one, never changes what it finds.

#[cfg(not(test))]
pub use std::time::Instant;

#[cfg(test)]
pub use stopped::{Instant, advance, stop};

/// The moment the standard clock's `at` stands for.
#[cfg(not(test))]
pub fn from_std(at: std::time::Instant) -> Instant {
    at
}

#[cfg(test)]
pub fn from_std(at: std::time::Instant) -> Instant {
    Instant(at)
}

#[cfg(test)]
mod stopped {
    use std::cell::Cell;
    use std::ops::{Add, AddAssign, Sub, SubAssign};
    use std::time::Duration;

    thread_local! {
        /// The moment this thread's clock stands at, once it is stopped.
        static STOPPED: Cell<Option<std::time::Instant>> = const { Cell::new(None) };
    }

    /// Stops this thread's clock where it is. Until [`advance`] moves it, no
    /// time passes on this thread, however long the work takes.
    pub fn stop() {
        STOPPED.with(|at| at.set(Some(std::time::Instant::now())));
    }

    /// Moves this thread's stopped clock `by` into the future.
    pub fn advance(by: Duration) {
        STOPPED.with(|at| {
            let now = at.get().expect("the clock is stopped first");
            at.set(Some(now + by));
        });
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
    pub struct Instant(pub(super) std::time::Instant);

    impl Instant {
        pub fn now() -> Self {
            Self(
                STOPPED
                    .with(Cell::get)
                    .unwrap_or_else(std::time::Instant::now),
            )
        }

        pub fn elapsed(&self) -> Duration {
            Self::now().saturating_duration_since(*self)
        }

        pub fn duration_since(&self, earlier: Self) -> Duration {
            self.0.duration_since(earlier.0)
        }

        pub fn checked_duration_since(&self, earlier: Self) -> Option<Duration> {
            self.0.checked_duration_since(earlier.0)
        }

        pub fn saturating_duration_since(&self, earlier: Self) -> Duration {
            self.0.saturating_duration_since(earlier.0)
        }

        pub fn checked_add(&self, by: Duration) -> Option<Self> {
            self.0.checked_add(by).map(Self)
        }

        pub fn checked_sub(&self, by: Duration) -> Option<Self> {
            self.0.checked_sub(by).map(Self)
        }
    }

    impl Add<Duration> for Instant {
        type Output = Self;

        fn add(self, by: Duration) -> Self {
            Self(self.0 + by)
        }
    }

    impl AddAssign<Duration> for Instant {
        fn add_assign(&mut self, by: Duration) {
            self.0 += by;
        }
    }

    impl Sub<Duration> for Instant {
        type Output = Self;

        fn sub(self, by: Duration) -> Self {
            Self(self.0 - by)
        }
    }

    impl SubAssign<Duration> for Instant {
        fn sub_assign(&mut self, by: Duration) {
            self.0 -= by;
        }
    }

    impl Sub for Instant {
        type Output = Duration;

        fn sub(self, earlier: Self) -> Duration {
            self.0 - earlier.0
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    /// A stopped clock moves only when told: a slow computer takes no
    /// simulated time.
    #[test]
    fn a_stopped_clock_moves_only_by_hand() {
        let moved = std::thread::spawn(|| {
            stop();
            let at = Instant::now();
            std::thread::sleep(Duration::from_millis(20));
            let still = at.elapsed();
            advance(Duration::from_secs(3));
            (still, at.elapsed())
        });
        let (still, moved) = moved.join().unwrap();
        assert_eq!(still, Duration::ZERO);
        assert_eq!(moved, Duration::from_secs(3));
        // Other threads keep the computer's clock.
        let at = Instant::now();
        std::thread::sleep(Duration::from_millis(5));
        assert!(at.elapsed() >= Duration::from_millis(5));
    }
}
