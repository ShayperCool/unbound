//! Long-running operations never block the UI thread. Only keep the latest byte count.
use anyhow::{Result, anyhow, ensure};
use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
        mpsc,
    },
    thread,
};

#[derive(Clone, Debug, Default)]
pub struct Progress {
    pub stage: String,
    pub done: u64,
    pub total: u64,
    pub history: Vec<String>,
}

#[derive(Default, Clone)]
pub struct Reporter {
    pub cancelled: Arc<AtomicBool>,
    state: Arc<Mutex<Progress>>,
}

impl Reporter {
    pub fn check(&self) -> Result<()> {
        ensure!(!self.cancelled.load(Ordering::Acquire), "Cancelled");
        Ok(())
    }

    pub fn snapshot(&self) -> Progress {
        self.state.lock().unwrap().clone()
    }

    pub fn report(&self, stage: &str, done: u64, total: u64) {
        let mut p = self.state.lock().unwrap();
        if p.stage != stage {
            p.stage = stage.to_owned();
            if p.history.len() >= 150 {
                p.history.drain(..50);
            }
            p.history.push(stage.to_owned());
        }
        p.done = done;
        p.total = total;
    }

    pub fn stage(&self, label: &str) {
        self.report(label, 0, 0);
    }
}

pub struct Task<T> {
    pub reporter: Reporter,
    result: mpsc::Receiver<Result<T>>,
}

impl<T: Send + 'static> Task<T> {
    pub fn start(label: &str, run: impl FnOnce(&Reporter) -> Result<T> + Send + 'static) -> Self {
        let (tx, result) = mpsc::channel();
        let reporter = Reporter::default();
        reporter.stage(label);
        let background = reporter.clone();
        let fail = tx.clone();
        if let Err(err) = thread::Builder::new()
            .name(format!("Hub {label}"))
            .spawn(move || {
                let _ = tx.send(run(&background));
            })
        {
            let _ = fail.send(Err(err.into()));
        }
        Self { reporter, result }
    }

    pub fn cancel(&self) {
        self.reporter.cancelled.store(true, Ordering::Release);
    }
    pub fn cancelling(&self) -> bool {
        self.reporter.check().is_err()
    }

    pub fn poll(&self) -> Option<Result<T>> {
        match self.result.try_recv() {
            Ok(value) => Some(value),
            Err(mpsc::TryRecvError::Empty) => None,
            Err(mpsc::TryRecvError::Disconnected) => {
                Some(Err(anyhow!("The background task stopped unexpectedly.")))
            }
        }
    }
}
