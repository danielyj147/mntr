#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BatchLimits {
    pub levels: usize,
    pub bytes: u64,
    pub age_seconds: f64,
}

impl Default for BatchLimits {
    fn default() -> Self {
        Self { levels: 48, bytes: 64 * 1024 * 1024, age_seconds: 5.0 }
    }
}

impl BatchLimits {
    pub fn unbounded() -> Self {
        Self { levels: usize::MAX, bytes: u64::MAX, age_seconds: f64::INFINITY }
    }
}
