use crate::client::Client;
use rgb_core::ipc::{DaemonRequest, UiState};
use std::collections::BTreeMap;
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Default)]
pub struct WorkerSnapshot {
    pub state: Option<UiState>,
    pub error: Option<String>,
}

enum Command {
    Preview { key: String, request: DaemonRequest },
    Immediate(DaemonRequest),
}

/// Background daemon I/O. The egui thread never waits on the control socket.
#[derive(Clone)]
pub struct UiWorker {
    tx: Sender<Command>,
    snapshot: Arc<Mutex<WorkerSnapshot>>,
}

impl UiWorker {
    pub fn spawn(client: Client) -> Self {
        let (tx, rx) = mpsc::channel();
        let snapshot = Arc::new(Mutex::new(WorkerSnapshot::default()));
        let worker_snapshot = snapshot.clone();
        thread::spawn(move || {
            let mut pending: BTreeMap<String, DaemonRequest> = BTreeMap::new();
            let mut last_send = Instant::now() - Duration::from_secs(1);
            let mut last_poll = Instant::now() - Duration::from_secs(1);
            loop {
                match rx.recv_timeout(Duration::from_millis(16)) {
                    Ok(Command::Preview { key, request }) => {
                        pending.insert(key, request);
                    }
                    Ok(Command::Immediate(request)) => {
                        if let Err(err) = client.request(&request) {
                            worker_snapshot.lock().unwrap().error = Some(err.to_string());
                        }
                    }
                    Err(RecvTimeoutError::Timeout) => {}
                    Err(RecvTimeoutError::Disconnected) => break,
                }
                if !pending.is_empty() && last_send.elapsed() >= Duration::from_millis(33) {
                    let batch: Vec<DaemonRequest> = pending.values().cloned().collect();
                    pending.clear();
                    for request in batch {
                        if let Err(err) = client.request(&request) {
                            worker_snapshot.lock().unwrap().error = Some(err.to_string());
                        }
                    }
                    last_send = Instant::now();
                }
                if last_poll.elapsed() >= Duration::from_millis(800) {
                    match client.state() {
                        Ok(state) => {
                            let mut slot = worker_snapshot.lock().unwrap();
                            slot.state = Some(state);
                            slot.error = None;
                        }
                        Err(err) => {
                            let mut slot = worker_snapshot.lock().unwrap();
                            slot.state = None;
                            slot.error = Some(err.to_string());
                        }
                    }
                    last_poll = Instant::now();
                }
            }
        });
        Self { tx, snapshot }
    }

    pub fn preview(&self, key: impl Into<String>, request: DaemonRequest) {
        let _ = self.tx.send(Command::Preview {
            key: key.into(),
            request,
        });
    }

    pub fn send(&self, request: DaemonRequest) {
        let _ = self.tx.send(Command::Immediate(request));
    }

    pub fn snapshot(&self) -> WorkerSnapshot {
        self.snapshot.lock().unwrap().clone()
    }
}
