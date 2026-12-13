//! Auth failure / outcome counters (reason labels; no secrets).

use std::collections::HashMap;
use std::sync::Mutex;

use alchemy_protocol::wt_control::WtCloseCode;

#[derive(Debug, Default)]
pub struct AuthMetrics {
    inner: Mutex<HashMap<&'static str, u64>>,
}

impl AuthMetrics {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn incr(&self, reason: &'static str) {
        let mut g = self.inner.lock().expect("metrics mutex");
        *g.entry(reason).or_insert(0) += 1;
    }

    pub fn incr_close(&self, code: WtCloseCode) {
        self.incr(code.as_str());
    }

    pub fn get(&self, reason: &str) -> u64 {
        let g = self.inner.lock().expect("metrics mutex");
        g.get(reason).copied().unwrap_or(0)
    }
}
