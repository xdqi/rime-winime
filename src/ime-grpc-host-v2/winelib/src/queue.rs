//! Bounded FIFO between the Linux reactor and the Wine entry thread.
use crate::win_model::{Context, KeyEvent};
use std::collections::HashMap;
use std::sync::{mpsc, Arc, Mutex};
use tokio::sync::oneshot;

pub const CAPACITY: usize = 16;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Open,
    Key(usize, KeyEvent),
    Context(usize),
    Commit(usize),
    Close(usize),
    Select(usize, u32),
}

#[derive(Debug, PartialEq)]
pub enum Reply {
    Opened(usize),
    Key {
        accepted: bool,
        request_release: bool,
    },
    Flag(bool),
    Context(Context),
    Commit(Option<String>),
}

#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    UnknownSession,
    Failed,
    Terminal,
    Unacked,
    Rejected,
}
pub type Outcome = Result<Reply, Error>;

#[derive(Debug)]
pub struct Delivery {
    outcome: Outcome,
    received: Option<oneshot::Sender<()>>,
}

impl Delivery {
    // Synchronous with constructing the RPC response; no further await point.
    pub fn accept(self) -> Outcome {
        if let Some(received) = self.received {
            received.send(()).map_err(|_| Error::Terminal)?;
        }
        self.outcome
    }
}

pub struct Job {
    command: Command,
    reply: oneshot::Sender<Delivery>,
}

#[derive(Debug, PartialEq, Eq)]
pub enum AdmissionError {
    Full,
    Closed,
}

// All service clones share one sender. Removing it is an admission barrier,
// even for requests on HTTP/2 connections that have not closed yet.
#[derive(Clone)]
pub struct Queue(Arc<Mutex<Option<mpsc::SyncSender<Job>>>>);

impl Queue {
    pub fn new() -> (Self, mpsc::Receiver<Job>) {
        let (tx, rx) = mpsc::sync_channel(CAPACITY);
        (Self(Arc::new(Mutex::new(Some(tx)))), rx)
    }

    pub fn submit(&self, command: Command) -> Result<oneshot::Receiver<Delivery>, AdmissionError> {
        let (reply, rx) = oneshot::channel();
        let guard = self.0.lock().unwrap();
        let tx = guard.as_ref().ok_or(AdmissionError::Closed)?;
        tx.try_send(Job { command, reply }).map_err(|e| match e {
            mpsc::TrySendError::Full(_) => AdmissionError::Full,
            mpsc::TrySendError::Disconnected(_) => AdmissionError::Closed,
        })?;
        Ok(rx)
    }

    pub fn close(&self) {
        self.0.lock().unwrap().take();
    }
}

// No Send bound: the closure can borrow a thread-affine engine. Dropping
// the receiver on failure also disconnects every queued reply channel.
pub fn drive(
    jobs: mpsc::Receiver<Job>,
    mut execute: impl FnMut(Command, &dyn Fn() -> bool) -> Outcome,
) -> Result<(), Error> {
    // A canceled read may have already drained an IME. Retain that text
    // until an RPC actually takes delivery, or the session is destroyed.
    let mut retry = HashMap::new();
    for Job { command, reply } in jobs {
        if reply.is_closed() && !matches!(command, Command::Close(_)) {
            continue;
        }
        let outcome = match command {
            Command::Commit(id) if retry.contains_key(&id) => Ok(Reply::Commit(retry.remove(&id))),
            Command::Key(id, _) | Command::Select(id, _) if retry.contains_key(&id) => {
                Err(Error::Unacked)
            }
            Command::Close(id) => {
                retry.remove(&id);
                execute(command, &|| true)
            }
            _ => execute(command, &|| !reply.is_closed()),
        };
        if let (Command::Commit(id), Ok(Reply::Commit(Some(text)))) = (command, &outcome) {
            let copy = text.clone();
            let (received, receipt) = oneshot::channel();
            if reply
                .send(Delivery {
                    outcome,
                    received: Some(received),
                })
                .is_err()
                || receipt.blocking_recv().is_err()
            {
                retry.insert(id, copy);
            }
            continue;
        }
        if let Ok(Reply::Opened(id)) = outcome {
            // A successful send can still be discarded before tonic polls the
            // waiter. Do not wait for a network ACK.
            let (received, receipt) = oneshot::channel();
            if reply
                .send(Delivery {
                    outcome,
                    received: Some(received),
                })
                .is_err()
                || receipt.blocking_recv().is_err()
            {
                execute(Command::Close(id), &|| true)?;
            }
            continue;
        }
        let fatal = matches!(outcome, Err(Error::Terminal));
        let _ = reply.send(Delivery {
            outcome,
            received: None,
        });
        if fatal {
            return Err(Error::Terminal);
        }
    }
    Ok(())
}
