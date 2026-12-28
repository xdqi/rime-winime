//! Deterministic admission and cancellation tests without a Wine runtime.
use crate::proto::rime_service_v2::{rime_service_server::RimeService, *};
use crate::queue::{drive, AdmissionError, Command, Queue, Reply, CAPACITY};
use crate::service::Service;
use ime_companion_abi as abi;
use tonic::{Code, Request};

#[test]
fn cancelled_jobs_preserve_fifo_and_admitted_close() {
    let (queue, jobs) = Queue::new();
    let active = queue.submit(Command::Key(1, Default::default())).unwrap();
    drop(queue.submit(Command::Commit(1)).unwrap());
    drop(queue.submit(Command::Select(1, 0)).unwrap());
    drop(queue.submit(Command::Close(1)).unwrap());
    let after = queue.submit(Command::Context(1)).unwrap();
    queue.clone().close();
    assert_eq!(
        queue.submit(Command::Open).unwrap_err(),
        AdmissionError::Closed
    );
    let mut active = Some(active);
    let mut calls = Vec::new();
    drive(jobs, |command, accept| {
        calls.push(command);
        if let Command::Key(..) = command {
            assert!(accept());
            drop(active.take());
            assert!(!accept());
        }
        if matches!(command, Command::Context(_)) {
            Err(abi::UNKNOWN_SESSION)
        } else {
            Ok(Reply::Flag(true))
        }
    })
    .unwrap();
    assert_eq!(
        calls,
        [
            Command::Key(1, Default::default()),
            Command::Close(1),
            Command::Context(1)
        ]
    );
    assert_eq!(
        after.blocking_recv().unwrap().accept(),
        Err(abi::UNKNOWN_SESSION)
    );
}

#[test]
fn unpublished_open_is_closed_and_fatal_error_disconnects_peers() {
    let (queue, jobs) = Queue::new();
    let mut open = Some(queue.submit(Command::Open).unwrap());
    let failed = queue.submit(Command::Commit(2)).unwrap();
    let pending = queue.submit(Command::Close(2)).unwrap();
    queue.close();
    let mut calls = Vec::new();
    let result = drive(jobs, |cmd, _| {
        calls.push(cmd);
        match cmd {
            Command::Open => {
                drop(open.take());
                Ok(Reply::Opened(3))
            }
            Command::Close(3) => Ok(Reply::Flag(true)),
            Command::Commit(2) => Err(abi::TERMINAL),
            _ => panic!("dispatched after failure"),
        }
    });
    assert_eq!(result, Err(abi::TERMINAL));
    assert_eq!(
        calls,
        [Command::Open, Command::Close(3), Command::Commit(2)]
    );
    assert_eq!(failed.blocking_recv().unwrap().accept(), Err(abi::TERMINAL));
    assert!(pending.blocking_recv().is_err());
}

#[test]
fn open_needs_receipt_even_after_the_owner_sent_the_id() {
    let (queue, jobs) = Queue::new();
    let first = queue.submit(Command::Open).unwrap();
    let second = queue.submit(Command::Open).unwrap();
    queue.close();
    let owner = std::thread::spawn(move || {
        let mut calls = Vec::new();
        drive(jobs, |command, _| {
            calls.push(command);
            match command {
                Command::Open => Ok(Reply::Opened(calls.len())),
                Command::Close(1) => Ok(Reply::Flag(true)),
                _ => panic!("unexpected cleanup"),
            }
        })
        .unwrap();
        calls
    });
    drop(first.blocking_recv().unwrap());
    assert_eq!(
        second.blocking_recv().unwrap().accept(),
        Ok(Reply::Opened(3))
    );
    assert_eq!(
        owner.join().unwrap(),
        [Command::Open, Command::Close(1), Command::Open]
    );
}

#[tokio::test]
async fn validation_bypasses_saturation() {
    let (queue, _jobs) = Queue::new();
    let service = Service::new(queue.clone());
    let _waiting: Vec<_> = (0..CAPACITY)
        .map(|_| queue.submit(Command::Open).unwrap())
        .collect();
    let error = service
        .open_session(Request::new(Default::default()))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::ResourceExhausted);
    let error = service
        .process_key(Request::new(Default::default()))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::InvalidArgument);
    let error = service
        .select_candidate_on_current_page(Request::new(SelectCandidateRequest {
            index: -1,
            ..Default::default()
        }))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::InvalidArgument);
    queue.close();
    let error = service
        .open_session(Request::new(Default::default()))
        .await
        .unwrap_err();
    assert_eq!(error.code(), Code::Unavailable);
}

#[tokio::test]
async fn invalid_sessions_keep_v2_defaults_without_id_aliases() {
    let (queue, jobs) = Queue::new();
    let service = Service::new(queue.clone());
    let worker = std::thread::spawn(move || {
        drive(jobs, |command, _| {
            assert!(matches!(
                command,
                Command::Key(0, _)
                    | Command::Close(0)
                    | Command::Select(0, _)
                    | Command::Commit(0)
                    | Command::Context(0)
            ));
            Err(abi::UNKNOWN_SESSION)
        })
    });
    let session_id = "18446744073709551617".to_string();
    let key = service
        .process_key(Request::new(ProcessKeyRequest {
            session_id: session_id.clone(),
            key_event: Some(Default::default()),
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(key.session_id, session_id);
    assert!(!key.accepted);
    assert!(key.session_expired);
    assert!(!key.request_release);
    let context = service
        .get_context(Request::new(GetContextRequest {
            session_id: session_id.clone(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(context.session_id, session_id);
    assert_eq!(context.context, Some(Default::default()));
    let commit = service
        .get_commit(Request::new(GetCommitRequest {
            session_id: session_id.clone(),
        }))
        .await
        .unwrap()
        .into_inner();
    assert!(!commit.has_commit);
    assert!(commit.commit_text.is_empty());
    assert!(
        !service
            .select_candidate_on_current_page(Request::new(SelectCandidateRequest {
                session_id: session_id.clone(),
                index: 0
            }))
            .await
            .unwrap()
            .into_inner()
            .success
    );
    assert!(
        service
            .destroy_session(Request::new(DestroySessionRequest { session_id }))
            .await
            .unwrap()
            .into_inner()
            .success
    );
    queue.close();
    worker.join().unwrap().unwrap();
}

#[tokio::test]
async fn key_reply_forwards_the_owner_release_decision() {
    let (queue, jobs) = Queue::new();
    let service = Service::new(queue.clone());
    let worker = std::thread::spawn(move || {
        drive(jobs, |cmd, _| {
            if cmd == Command::Open {
                return Ok(Reply::Opened(1));
            }
            let Command::Key(1, _) = cmd else {
                panic!("unexpected job")
            };
            Ok(Reply::Key {
                accepted: true,
                request_release: true,
            })
        })
    });
    let session_id = service
        .open_session(Request::new(Default::default()))
        .await
        .unwrap()
        .into_inner()
        .session_id;
    let reply = service
        .process_key(Request::new(ProcessKeyRequest {
            session_id: session_id.clone(),
            key_event: Some(Default::default()),
        }))
        .await
        .unwrap()
        .into_inner();
    assert_eq!(reply.session_id, session_id);
    assert!(!reply.session_expired);
    assert!(reply.accepted && reply.request_release);
    queue.close();
    worker.join().unwrap().unwrap();
}
