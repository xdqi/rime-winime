//! Run shared cases against a fresh, isolated Sogou or QQ Pinyin host.
//! Ignored cases name their required TIP. Never use a live service.
//! GRPC_SERVER_ADDR=http://127.0.0.1:50051 cargo test --test test_grpc_candidates
mod common;
mod lifecycle;

use ime_grpc_host_v2::proto::rime_service_v2::{
    rime_service_client::RimeServiceClient, DestroySessionRequest, GetCommitRequest,
    GetContextRequest, KeyEvent, MenuProto, OpenSessionRequest, ProcessKeyRequest,
    ProcessKeyResponse, RimeContextProto, SelectCandidateRequest,
};
use tonic::transport::Channel;
use xkeysym::key;

struct Client(RimeServiceClient<Channel>);

impl Client {
    async fn connect() -> Self {
        Self(common::connect().await)
    }

    async fn open(&mut self) -> String {
        let id = self
            .0
            .open_session(OpenSessionRequest::default())
            .await
            .unwrap()
            .into_inner()
            .session_id;
        assert!(!id.is_empty());
        id
    }

    async fn close(&mut self, id: &str) {
        let reply = self
            .0
            .destroy_session(DestroySessionRequest {
                session_id: id.into(),
            })
            .await
            .unwrap()
            .into_inner();
        assert!(reply.success);
    }

    async fn event(&mut self, id: &str, keycode: u32, modifier: u32) -> ProcessKeyResponse {
        let reply = self
            .0
            .process_key(ProcessKeyRequest {
                session_id: id.into(),
                key_event: Some(KeyEvent { keycode, modifier }),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(reply.session_id, id);
        reply
    }

    async fn key(&mut self, id: &str, keycode: u32) {
        let reply = self.event(id, keycode, 0).await;
        assert!(reply.accepted && !reply.session_expired, "key {keycode:#x}");
    }

    async fn type_word(&mut self, id: &str, word: &str) {
        for byte in word.bytes() {
            self.key(id, byte.into()).await;
        }
    }

    async fn context(&mut self, id: &str) -> RimeContextProto {
        let reply = self
            .0
            .get_context(GetContextRequest {
                session_id: id.into(),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(reply.session_id, id);
        reply.context.unwrap()
    }

    async fn menu(&mut self, id: &str) -> MenuProto {
        let menu = self.context(id).await.menu.expect("no candidate menu");
        assert_eq!(menu.num_candidates as usize, menu.candidates.len());
        assert!(menu.page_size >= menu.num_candidates);
        assert!((0..menu.num_candidates).contains(&menu.highlighted_candidate_index));
        menu
    }

    async fn commit(&mut self, id: &str) -> String {
        let reply = self
            .0
            .get_commit(GetCommitRequest {
                session_id: id.into(),
            })
            .await
            .unwrap()
            .into_inner();
        assert_eq!(reply.session_id, id);
        common::commit_text(reply).unwrap_or_default()
    }

    async fn select(&mut self, id: &str, index: i32) -> bool {
        self.0
            .select_candidate_on_current_page(SelectCandidateRequest {
                session_id: id.into(),
                index,
            })
            .await
            .unwrap()
            .into_inner()
            .success
    }
}

#[tokio::test]
async fn closing_a_does_not_replace_b_or_mix_pending_commits() {
    let mut client = Client::connect().await;
    let a = client.open().await;
    let b = client.open().await;
    client.type_word(&b, "shi").await;
    let before = client.context(&b).await;
    client.close(&a).await;
    let c = client.open().await;
    assert_ne!(b, c);
    assert_ne!(a, c);
    client.type_word(&c, "ni").await;
    assert_eq!(client.context(&b).await, before);
    let first_c = client.menu(&c).await.candidates[0].text.clone();
    client.key(&c, key::space).await;
    client.key(&b, key::space).await;
    assert_eq!(
        client.commit(&b).await,
        before.menu.unwrap().candidates[0].text
    );
    assert_eq!(client.commit(&c).await, first_c);
    assert!(client.commit(&c).await.is_empty());
    client.close(&b).await;
    client.close(&c).await;
}

#[tokio::test]
async fn paging_highlight_and_selection_use_the_visible_page() {
    let mut client = Client::connect().await;
    let id = client.open().await;
    client.type_word(&id, "ni").await;
    let first = client.menu(&id).await;
    assert_eq!(first.page_no, 0);
    assert!(first.num_candidates >= 2);
    client.key(&id, key::Right).await;
    assert_eq!(client.menu(&id).await.highlighted_candidate_index, 1);
    client.key(&id, key::Left).await;
    assert_eq!(client.menu(&id).await.highlighted_candidate_index, 0);
    client.key(&id, key::Next).await;
    let second = client.menu(&id).await;
    assert_ne!(second.candidates, first.candidates);
    assert_eq!(second.page_no, 1);
    assert!(!client.select(&id, second.num_candidates).await);
    assert_eq!(client.menu(&id).await, second);
    client.key(&id, key::Prior).await;
    assert_eq!(client.menu(&id).await.page_no, 0);
    client.key(&id, key::Next).await;
    // A fresh QQ snapshot may have just one entry after another session
    // committed the same input. Check the actual page, not a fixed capacity.
    let page = client.menu(&id).await;
    assert_eq!(page.page_no, 1);
    client.key(&id, key::Right).await;
    let highlighted = client.menu(&id).await;
    assert_eq!(highlighted.page_no, 1);
    assert_eq!(highlighted.candidates, page.candidates);
    assert_eq!(
        highlighted.highlighted_candidate_index,
        (page.num_candidates - 1).min(1)
    );
    assert!(client.select(&id, 0).await);
    assert_eq!(client.commit(&id).await, highlighted.candidates[0].text);
    assert!(client.context(&id).await.menu.is_none());
    assert!(!client.select(&id, 0).await);
    assert!(client.commit(&id).await.is_empty());
    client.close(&id).await;
}

#[tokio::test]
async fn v_mode_selection_is_not_a_numeric_keystroke() {
    let mut client = Client::connect().await;
    let id = client.open().await;
    client.type_word(&id, "v123").await;
    let menu = client.menu(&id).await;
    client.key(&id, key::Next).await;
    let end = client.menu(&id).await;
    assert_eq!(end.candidates, menu.candidates);
    assert!(end.is_last_page);
    assert_eq!(end.page_no, 0);
    assert!(client.select(&id, 1).await);
    assert_eq!(client.commit(&id).await, menu.candidates[1].text);
    assert!(client.commit(&id).await.is_empty());
    client.close(&id).await;
}

// A single TIP can appear to preserve a menu yet append B's keystrokes to A.
// Resume both compositions, then confirm through two different public paths.
#[tokio::test]
async fn interleaved_sessions_resume_their_own_compositions() {
    let mut client = Client::connect().await;
    let a = client.open().await;
    client.type_word(&a, "ni").await;
    let a_before = client.context(&a).await;
    let b = client.open().await;
    client.type_word(&b, "shi").await;
    let b_before = client.context(&b).await;
    assert_eq!(client.context(&a).await, a_before);
    client.type_word(&a, "hao").await;
    let a_after = client.context(&a).await;
    assert_eq!(a_after.composition.unwrap().preedit, "nihao");
    assert_eq!(client.context(&b).await, b_before);
    client.type_word(&b, "jie").await;
    let b_after = client.context(&b).await;
    assert_eq!(b_after.composition.unwrap().preedit, "shijie");
    assert!(client.select(&a, 1).await);
    client.key(&b, key::space).await;
    assert_eq!(
        client.commit(&b).await,
        b_after.menu.unwrap().candidates[0].text
    );
    assert_eq!(
        client.commit(&a).await,
        a_after.menu.unwrap().candidates[1].text
    );
    assert!(client.commit(&a).await.is_empty());
    assert!(client.commit(&b).await.is_empty());
    client.close(&a).await;
    client.close(&b).await;
}

// These tests require different TIPs. Run one at a time against the named
// service, with `-- --ignored --exact <test_name>` and a clean dictionary.
#[tokio::test]
#[ignore = "requires isolated Sogou 16.11 TSF with a private Wine desktop and clipboard"]
async fn sogou_multiline_commit_follows_the_confirming_session() {
    let mut client = Client::connect().await;
    let a = client.open().await;
    let b = client.open().await;
    // The system phrase dictionary loads asynchronously. The original menu
    // does not refresh, so never press 2 until we know what it would select.
    let label = "16.11.0.6387…";
    tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
            for byte in b"banben" {
                client.key(&a, (*byte).into()).await;
                client.key(&b, (*byte).into()).await;
            }
            let ready = |menu: MenuProto| {
                menu.candidates
                    .get(1)
                    .is_some_and(|item| item.text == label)
            };
            if ready(client.menu(&a).await) && ready(client.menu(&b).await) {
                break;
            }
            for id in [&a, &b] {
                client.key(id, key::Escape).await;
                assert!(client.commit(id).await.is_empty());
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
    })
    .await
    .expect("both sessions must offer the version phrase within five seconds");
    let expected = "16.11.0.6387\r\n系统词频: 630211129\r\n编译时间: Nov 19 2026 23:29:22";
    let b_before = client.context(&b).await;
    assert_eq!(client.menu(&a).await.candidates[1].text, label);
    client.key(&a, key::_2).await;
    assert_eq!(client.commit(&a).await, expected);
    assert!(client.commit(&a).await.is_empty());
    assert!(client.commit(&b).await.is_empty());
    assert_eq!(client.context(&b).await, b_before);
    assert_eq!(client.menu(&b).await.candidates[1].text, label);
    assert!(client.select(&b, 1).await);
    assert_eq!(client.commit(&b).await, expected);
    assert!(client.commit(&b).await.is_empty());
    assert!(client.commit(&a).await.is_empty());
    client.close(&b).await;

    client.type_word(&a, "banben").await;
    assert_eq!(client.menu(&a).await.candidates[1].text, label);
    assert!(client.select(&a, 1).await);
    assert_eq!(client.commit(&a).await, expected);
    client.type_word(&a, "ni").await;
    client.key(&a, key::Escape).await;
    assert!(client.commit(&a).await.is_empty());
    client.type_word(&a, "nihao").await;
    client.key(&a, key::space).await;
    assert_eq!(client.commit(&a).await, "你好");
    client.close(&a).await;
}

#[tokio::test]
#[ignore = "requires a fresh WeType 3.0.5 TSF host"]
async fn wetype_mouse_confirmation_clears_the_native_engine() {
    let mut client = Client::connect().await;
    let id = client.open().await;
    client.type_word(&id, "nihao").await;
    let menu = client.menu(&id).await;
    assert_eq!(menu.candidates[0].text, "你好");
    assert!(client.select(&id, 1).await);
    assert_eq!(client.commit(&id).await, menu.candidates[1].text);
    assert!(client.commit(&id).await.is_empty());
    let empty = client.context(&id).await;
    assert!(empty.menu.is_none() && empty.composition.is_none());
    client.type_word(&id, "shijie").await;
    assert_eq!(client.menu(&id).await.candidates[0].text, "世界");
    client.key(&id, key::space).await;
    assert_eq!(client.commit(&id).await, "世界");
    client.close(&id).await;
}

#[tokio::test]
#[ignore = "requires a fresh Google Japanese Input 3.35 TSF host"]
async fn japanese_conversion_replaces_the_same_composition() {
    let mut client = Client::connect().await;
    let id = client.open().await;
    for (roman, kana, kanji) in [
        ("nihonn", "にほん", "日本"),
        ("toukyou", "とうきょう", "東京"),
    ] {
        client.type_word(&id, roman).await;
        assert_eq!(client.context(&id).await.composition.unwrap().preedit, kana);
        client.key(&id, key::space).await;
        assert_eq!(
            client.context(&id).await.composition.unwrap().preedit,
            kanji
        );
        assert!(client.commit(&id).await.is_empty());
        client.key(&id, key::Return).await;
        assert_eq!(client.commit(&id).await, kanji);
        assert!(client.commit(&id).await.is_empty());
    }
    client.type_word(&id, "kana").await;
    client.key(&id, key::Escape).await;
    assert!(client.context(&id).await.composition.is_none());
    assert!(client.commit(&id).await.is_empty());
    client.close(&id).await;
}

// Close the last document before reopening: the worker must be able to
// activate the same TIP again without a process restart or a second client.
#[tokio::test]
#[ignore = "requires an isolated WeType 3.0.5 TSF host"]
async fn wetype_reopens_after_last_close() {
    let mut client = Client::connect().await;
    for _ in 0..3 {
        let id = client.open().await;
        let empty = client.context(&id).await;
        assert!(empty.menu.is_none() && empty.composition.is_none());
        assert!(client.commit(&id).await.is_empty());
        client.type_word(&id, "shijie").await;
        assert_eq!(client.menu(&id).await.candidates[0].text, "世界");
        client.key(&id, key::space).await;
        assert_eq!(client.commit(&id).await, "世界");
        assert!(client.commit(&id).await.is_empty());
        client.close(&id).await;
    }
}

#[tokio::test]
#[ignore = "requires an isolated Google Japanese Input 3.35 TSF host"]
async fn japanese_reopens_after_last_close() {
    let mut client = Client::connect().await;
    for _ in 0..3 {
        let id = client.open().await;
        let empty = client.context(&id).await;
        assert!(empty.menu.is_none() && empty.composition.is_none());
        assert!(client.commit(&id).await.is_empty());
        client.type_word(&id, "nihonn").await;
        assert_eq!(
            client.context(&id).await.composition.unwrap().preedit,
            "にほん"
        );
        client.key(&id, key::space).await;
        assert_eq!(
            client.context(&id).await.composition.unwrap().preedit,
            "日本"
        );
        assert!(client.commit(&id).await.is_empty());
        client.key(&id, key::Return).await;
        assert_eq!(client.commit(&id).await, "日本");
        assert!(client.commit(&id).await.is_empty());
        client.close(&id).await;
    }
}

// Check the visible page and its preedit in one reply. This fixture has nine
// entries on each of the first two pages, not the whole native list.
fn japanese_page(context: &RimeContextProto, number: i32, highlight: usize) -> &MenuProto {
    let menu = context.menu.as_ref().expect("no Japanese candidate menu");
    assert_eq!(menu.page_no, number);
    assert_eq!(menu.page_size, 9);
    assert_eq!(menu.num_candidates, 9);
    assert_eq!(menu.candidates.len(), 9);
    assert!(!menu.is_last_page);
    assert_eq!(menu.highlighted_candidate_index, highlight as i32);
    let current = &menu.candidates[highlight].text;
    assert!(!current.is_empty());
    assert_eq!(&context.composition.as_ref().unwrap().preedit, current);
    assert_ne!(menu.candidates[0].text, menu.candidates[1].text);
    menu
}

async fn japanese_menu(client: &mut Client, id: &str) -> MenuProto {
    // A fresh dictionary does not reliably offer a list for the first word.
    // The preceding sentence is part of the fixture, not a host workaround.
    client.key(id, key::period).await;
    assert!(client.commit(id).await.is_empty());
    client.key(id, key::Return).await;
    assert_eq!(client.commit(id).await, "。");
    client.type_word(id, "nihonn").await;
    client.key(id, key::space).await;
    assert!(client.commit(id).await.is_empty());
    assert_eq!(
        client.context(id).await.composition.unwrap().preedit,
        "日本"
    );
    client.key(id, key::space).await;
    assert!(client.commit(id).await.is_empty());
    japanese_page(&client.context(id).await, 0, 1).clone()
}

async fn japanese_click(client: &mut Client, id: &str, index: i32, expected: &str) {
    // Always observe both outputs, even when the host declined the selection.
    let accepted = client.select(id, index).await;
    assert!(client.commit(id).await.is_empty());
    let selected = client.context(id).await;
    assert!(selected.menu.is_none() && selected.commit_text_preview.is_empty());
    assert_eq!(selected.composition.as_ref().unwrap().preedit, expected);
    tokio::time::sleep(std::time::Duration::from_millis(45)).await;
    assert!(client.commit(id).await.is_empty());
    assert_eq!(client.context(id).await, selected);
    assert!(accepted, "selection of {expected:?} was not acknowledged");
}

async fn japanese_return(client: &mut Client, id: &str, expected: &str) {
    client.key(id, key::Return).await;
    assert_eq!(client.commit(id).await, expected);
    assert_eq!(client.context(id).await, RimeContextProto::default());
    assert!(client.commit(id).await.is_empty());
}

#[tokio::test]
#[ignore = "requires a fresh Google Japanese Input 3.35 TSF host"]
async fn japanese_return_commits_the_highlight() {
    let mut client = Client::connect().await;
    let id = client.open().await;
    let menu = japanese_menu(&mut client, &id).await;
    japanese_return(&mut client, &id, &menu.candidates[1].text).await;
    client.close(&id).await;
}

#[tokio::test]
#[ignore = "requires a fresh Google Japanese Input 3.35 TSF host"]
async fn japanese_highlight_click_can_be_cancelled() {
    let mut client = Client::connect().await;
    let id = client.open().await;
    let menu = japanese_menu(&mut client, &id).await;
    japanese_click(&mut client, &id, 1, &menu.candidates[1].text).await;
    client.key(&id, key::Escape).await;
    assert!(client.commit(&id).await.is_empty());
    assert_eq!(
        client.context(&id).await.composition.unwrap().preedit,
        "にほん"
    );
    client.key(&id, key::Escape).await;
    assert!(client.commit(&id).await.is_empty());
    assert_eq!(client.context(&id).await, RimeContextProto::default());
    client.close(&id).await;
}

#[tokio::test]
#[ignore = "requires a fresh Google Japanese Input 3.35 TSF host"]
async fn japanese_click_preserves_the_next_conversion() {
    let mut client = Client::connect().await;
    let id = client.open().await;
    let menu = japanese_menu(&mut client, &id).await;
    let index = menu
        .candidates
        .iter()
        .position(|item| item.text == "二本")
        .expect("expected 二本 on the first page");
    japanese_click(&mut client, &id, index as i32, "二本").await;
    for code in b"toukyou " {
        client.key(&id, u32::from(*code)).await;
        assert!(client.commit(&id).await.is_empty());
    }
    assert_eq!(
        client.context(&id).await.composition.unwrap().preedit,
        "二本東京"
    );
    japanese_return(&mut client, &id, "二本東京").await;
    client.close(&id).await;
}

#[tokio::test]
#[ignore = "requires a fresh Google Japanese Input 3.35 TSF host"]
async fn japanese_second_page_click_waits_for_return() {
    let mut client = Client::connect().await;
    let id = client.open().await;
    let first = japanese_menu(&mut client, &id).await;
    client.key(&id, key::Next).await;
    assert!(client.commit(&id).await.is_empty());
    let before = client.context(&id).await;
    let page = japanese_page(&before, 1, 0);
    let target = &page.candidates[1].text;
    assert!(!target.is_empty());
    assert_ne!(target, &first.candidates[1].text);
    assert!(!client.select(&id, 9).await);
    assert!(client.commit(&id).await.is_empty());
    assert_eq!(client.context(&id).await, before);
    japanese_click(&mut client, &id, 1, target).await;
    japanese_return(&mut client, &id, target).await;
    client.close(&id).await;
}

#[tokio::test]
#[ignore = "requires an isolated Sogou 16.11 UI-less TSF host"]
async fn reopened_session_gets_a_clean_document_not_just_an_empty_snapshot() {
    let mut client = Client::connect().await;
    let peer = client.open().await;
    client.type_word(&peer, "ni").await;
    for abandoned in ["ni", "nihao ", "banben", "ni", "shi"] {
        let old = client.open().await;
        client.type_word(&old, abandoned).await;
        client.close(&old).await;
        let id = client.open().await;
        assert_ne!(id, old);
        assert_eq!(client.context(&id).await, RimeContextProto::default());
        assert!(client.commit(&id).await.is_empty());
        client.type_word(&id, "shijie").await;
        assert_eq!(client.menu(&id).await.candidates[0].text, "世界");
        client.key(&id, key::space).await;
        assert!(client.commit(&old).await.is_empty());
        assert_eq!(client.commit(&id).await, "世界");
        assert!(client.commit(&id).await.is_empty());
        client.close(&id).await;
    }
    client.type_word(&peer, "hao ").await;
    assert_eq!(client.commit(&peer).await, "你好");
    assert!(client.commit(&peer).await.is_empty());
    client.close(&peer).await;
}
