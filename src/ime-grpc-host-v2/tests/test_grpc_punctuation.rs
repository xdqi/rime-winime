//! Requires GRPC_SERVER_ADDR pointing at a fresh, isolated Pinyin test host.
//! The ignored probe prints observations, not regression verdicts.
mod common;
mod pinyin;

use ime_grpc_host_v2::proto::rime_service_v2::{
    rime_service_client::RimeServiceClient, DestroySessionRequest, GetCommitRequest,
    GetContextRequest, KeyEvent, OpenSessionRequest, ProcessKeyRequest,
};
use tonic::transport::Channel;
use xkeysym::key;

struct Session {
    client: RimeServiceClient<Channel>,
    id: String,
}

#[derive(Debug)]
struct Step {
    accepted: bool,
    commit: Option<String>,
    preedit: String,
}

impl Session {
    async fn open() -> Self {
        let mut client = common::connect().await;
        let id = client
            .open_session(OpenSessionRequest::default())
            .await
            .expect("OpenSession failed")
            .into_inner()
            .session_id;
        assert!(!id.is_empty(), "missing session ID");
        Self { client, id }
    }

    async fn close(mut self) {
        self.client
            .destroy_session(DestroySessionRequest {
                session_id: self.id,
            })
            .await
            .expect("DestroySession failed");
    }

    async fn commit(&mut self) -> Option<String> {
        let reply = self
            .client
            .get_commit(GetCommitRequest {
                session_id: self.id.clone(),
            })
            .await
            .expect("GetCommit failed")
            .into_inner();
        common::commit_text(reply)
    }

    async fn press(&mut self, keycode: u32, modifier: u32) -> Step {
        let accepted = self
            .client
            .process_key(ProcessKeyRequest {
                session_id: self.id.clone(),
                key_event: Some(KeyEvent { keycode, modifier }),
            })
            .await
            .expect("ProcessKey failed")
            .into_inner()
            .accepted;
        // Match RemoteProcessor even on rejection: GetContext can pump more
        // messages, so reading it first could hide a late commit.
        let commit = self.commit().await;
        let preedit = self
            .client
            .get_context(GetContextRequest {
                session_id: self.id.clone(),
            })
            .await
            .expect("GetContext failed")
            .into_inner()
            .context
            .expect("missing context")
            .composition
            .map(|c| c.preedit)
            .unwrap_or_default();
        Step {
            accepted,
            commit,
            preedit,
        }
    }
}

#[tokio::test]
async fn test_editing_keys_do_not_replay_commits() {
    let mut session = Session::open().await;
    for _ in 0..2 {
        let step = session.press(key::comma, 0).await;
        assert!(step.accepted, "idle comma must not pass through");
        assert_eq!(step.commit.as_deref(), Some("，"));
        assert!(step.preedit.is_empty());
    }

    for key in [
        key::BackSpace,
        key::BackSpace,
        key::Left,
        key::Delete,
        key::Escape,
    ] {
        let step = session.press(key, 0).await;
        assert_eq!(step.commit, None, "after key {key:#x}");
        assert!(step.preedit.is_empty());
        if key == key::BackSpace {
            assert!(!step.accepted, "idle Backspace must reach the application");
        }
    }

    for key in [key::n, key::i] {
        let step = session.press(key, 0).await;
        assert!(step.accepted);
        assert_eq!(step.commit, None);
        assert!(!step.preedit.is_empty());
    }
    for (consumed, preedit) in [(true, "n"), (true, ""), (false, "")] {
        let step = session.press(key::BackSpace, 0).await;
        assert_eq!(step.accepted, consumed);
        assert_eq!(step.commit, None);
        assert_eq!(step.preedit, preedit);
    }
    session.close().await;
}

#[tokio::test]
async fn test_grpc_nihao_commit() {
    let mut session = Session::open().await;
    for &byte in b"nihao " {
        let step = session.press(byte.into(), 0).await;
        pinyin::check_nihao_step(byte, step.accepted, step.commit.as_deref(), &step.preedit);
    }
    let repeated = session.commit().await;
    session.close().await;
    assert_eq!(repeated, None, "GetCommit replayed the conversion");
}

#[tokio::test]
#[ignore = "diagnostic only: punctuation and Shift behavior depend on the IME and its settings"]
async fn probe_punctuation_and_shift() {
    for input in ["nihao,", ",", "kkk", "1.."] {
        // Shift alone can leave a composition active. Do not leak it into the next probe.
        let mut session = Session::open().await;
        for c in input.chars() {
            println!("{c:?}: {:?}", session.press(c.into(), 0).await);
        }
        if input == "kkk" {
            println!("Shift: {:?}", session.press(key::Shift_L, 1).await);
        }
        session.close().await;
    }
}
