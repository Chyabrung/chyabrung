//! Load tests: many visitors sending the same request at the same time.

use crate::{TestClient, TestRequest};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A load test, made by [`TestRequest::load`].
#[derive(Debug, Clone)]
#[must_use = "a load test starts with `.run().await`"]
pub struct LoadTest {
    request: TestRequest,
    users: usize,
    requests: usize,
    during: Option<Duration>,
}

impl TestRequest {
    /// Send this request many times at once, to see how fast the app answers:
    ///
    /// ```ignore
    /// let report = client.get("/posts").load().users(50).requests(2_000).run().await;
    /// report.assert_no_errors().assert_p95(100.milliseconds());
    /// ```
    pub fn load(self) -> LoadTest {
        LoadTest {
            request: self,
            users: 10,
            requests: 1_000,
            during: None,
        }
    }
}

impl LoadTest {
    /// How many visitors there are (10). Each has their own cookies and sends
    /// the next request when the answer to the last one is there.
    pub fn users(mut self, users: usize) -> Self {
        self.users = users.max(1);
        self
    }

    /// How many requests all visitors send together (1,000).
    pub fn requests(mut self, requests: usize) -> Self {
        self.requests = requests;
        self.during = None;
        self
    }

    /// Send requests for this long, however many that are.
    pub fn during(mut self, time: Duration) -> Self {
        self.during = Some(time);
        self
    }

    /// Run it.
    pub async fn run(self) -> LoadReport {
        let sent = Arc::new(AtomicUsize::new(0));
        let failure = Arc::new(Mutex::new(None));
        let start = Instant::now();
        let mut users = Vec::with_capacity(self.users);
        for _ in 0..self.users {
            let cookies = self.request.client.lock().clone();
            let client = TestClient {
                svc: self.request.client.svc.clone(),
                jar: Arc::new(Mutex::new(cookies)),
                host: self.request.client.host.clone(),
            };
            let request = TestRequest {
                client,
                ..self.request.clone()
            };
            let (sent, failure, during, requests) =
                (sent.clone(), failure.clone(), self.during, self.requests);
            users.push(chyabrung_core::task::spawn(async move {
                let mut answers = Vec::new();
                loop {
                    let more = match during {
                        Some(time) => start.elapsed() < time,
                        None => sent.fetch_add(1, Ordering::Relaxed) < requests,
                    };
                    if !more {
                        return answers;
                    }
                    let request = request.clone();
                    let began = Instant::now();
                    let response = request.send().await;
                    answers.push((began.elapsed(), response.status.as_u16()));
                    if response.status.as_u16() >= 400 {
                        let mut first = failure.lock().unwrap_or_else(|e| e.into_inner());
                        first.get_or_insert_with(|| {
                            format!("{}\n{}", response.status, response.text())
                        });
                    }
                    // Let the other visitors have their turn.
                    tokio::task::yield_now().await;
                }
            }));
        }
        let mut times = Vec::new();
        let mut statuses = BTreeMap::new();
        for user in users {
            let answers = match user.await {
                Ok(answers) => answers,
                Err(e) if e.is_panic() => std::panic::resume_unwind(e.into_panic()),
                Err(e) => panic!("load test: {e}"),
            };
            for (time, status) in answers {
                times.push(time);
                *statuses.entry(status).or_insert(0) += 1;
            }
        }
        let took = start.elapsed();
        times.sort_unstable();
        let failure = failure.lock().unwrap_or_else(|e| e.into_inner()).take();
        LoadReport {
            times,
            statuses,
            took,
            failure,
        }
    }
}

/// What a load test measured. Print it with `println!("{report}")`.
#[derive(Debug, Clone)]
pub struct LoadReport {
    /// From fast to slow.
    times: Vec<Duration>,
    /// How many answers had each status.
    pub statuses: BTreeMap<u16, usize>,
    /// How long the whole test took.
    pub took: Duration,
    failure: Option<String>,
}

impl LoadReport {
    /// How many requests were answered.
    pub fn requests(&self) -> usize {
        self.times.len()
    }

    /// How many answers had a status of 400 or more.
    pub fn errors(&self) -> usize {
        self.statuses.range(400..).map(|(_, n)| n).sum()
    }

    /// Answers per second.
    pub fn per_second(&self) -> f64 {
        self.requests() as f64 / self.took.as_secs_f64().max(f64::EPSILON)
    }

    /// The time in which `percent` of the requests were answered:
    /// `percentile(95.0)` is the time that only 1 in 20 took longer than.
    pub fn percentile(&self, percent: f64) -> Duration {
        let rank = (percent / 100.0 * self.times.len() as f64).ceil() as usize;
        self.times
            .get(rank.clamp(1, self.times.len().max(1)) - 1)
            .copied()
            .unwrap_or_default()
    }

    /// Assert that no answer had a status of 400 or more.
    #[track_caller]
    pub fn assert_no_errors(self) -> Self {
        if let Some(first) = &self.failure {
            panic!(
                "{} of {} requests failed. The first one:\n{first}\n\n{self}",
                self.errors(),
                self.requests()
            );
        }
        self
    }

    /// Assert that 95 of 100 requests were answered within `max`.
    #[track_caller]
    pub fn assert_p95(self, max: Duration) -> Self {
        let p95 = self.percentile(95.0);
        assert!(
            p95 <= max,
            "95% of the requests should take at most {max:.1?}, but took up to {p95:.1?}\n\n{self}"
        );
        self
    }

    /// Assert that the app answered at least `min` requests per second.
    #[track_caller]
    pub fn assert_per_second(self, min: u32) -> Self {
        assert!(
            self.per_second() >= f64::from(min),
            "expected at least {min} requests per second\n\n{self}"
        );
        self
    }
}

impl std::fmt::Display for LoadReport {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        writeln!(
            f,
            "requests    {} in {:.1?}, {} failed",
            self.requests(),
            self.took,
            self.errors()
        )?;
        writeln!(f, "per second  {:.0}", self.per_second())?;
        write!(
            f,
            "times       50% {:.1?}   95% {:.1?}   99% {:.1?}   slowest {:.1?}",
            self.percentile(50.0),
            self.percentile(95.0),
            self.percentile(99.0),
            self.percentile(100.0)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles() {
        let report = |n: u64| LoadReport {
            times: (1..=n).map(Duration::from_millis).collect(),
            statuses: BTreeMap::new(),
            took: Duration::from_secs(1),
            failure: None,
        };
        assert_eq!(report(100).percentile(95.0), Duration::from_millis(95));
        assert_eq!(report(100).percentile(100.0), Duration::from_millis(100));
        assert_eq!(report(1).percentile(50.0), Duration::from_millis(1));
        assert_eq!(report(0).percentile(50.0), Duration::ZERO);
    }
}
