use serde_json::Value;
use std::sync::{Arc, Mutex};
use std::time::Instant;

#[derive(Debug, Clone)]
pub struct WriteEvent {
    pub at: Instant,
    pub source: &'static str,
    pub method: String,
    pub payload: Value,
    pub media_busy: bool,
}

#[derive(Clone, Default)]
pub struct Recorder {
    inner: Arc<Mutex<Vec<WriteEvent>>>,
}

impl Recorder {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn record(&self, source: &'static str, method: impl Into<String>, payload: Value, media_busy: bool) {
        self.inner.lock().unwrap().push(WriteEvent {
            at: Instant::now(),
            source,
            method: method.into(),
            payload,
            media_busy,
        });
    }

    pub fn events(&self) -> Vec<WriteEvent> {
        self.inner.lock().unwrap().clone()
    }

    pub fn methods(&self) -> Vec<String> {
        self.events().into_iter().map(|event| event.method).collect()
    }

    pub fn count_prefix(&self, prefix: &str) -> usize {
        self.events()
            .iter()
            .filter(|event| event.method.starts_with(prefix))
            .count()
    }
}
