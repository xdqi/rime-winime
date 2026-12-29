//! Opt-in real-IME checks. Only the supervised case needs the Linux runner.
use super::{key, Client, RimeContextProto};
use std::io::{self, Write};

async fn composing(client: &mut Client, id: &str, expected: &str) {
    assert!(client.commit(id).await.is_empty());
    let ctx = client.context(id).await;
    assert_eq!(ctx.composition.unwrap().preedit, expected);
    assert!(!ctx.menu.unwrap().candidates.is_empty());
}

async fn committed(client: &mut Client, id: &str, expected: &str) {
    assert_eq!(client.commit(id).await, expected);
    let ctx = client.context(id).await;
    assert!(ctx.composition.unwrap_or_default().preedit.is_empty());
    assert!(ctx.menu.is_none());
    assert!(client.commit(id).await.is_empty());
}

#[tokio::test]
#[ignore = "requires fresh QQ 6.6 or Sogou 16.3 IMM dictionaries"]
async fn partial_selection_commits_the_whole_phrase_once() {
    let mut client = Client::connect().await;
    let id = client.open().await;
    for byte in b"nihaoshijie" {
        client.key(&id, (*byte).into()).await;
        assert!(client.commit(&id).await.is_empty());
        assert!(!client.menu(&id).await.candidates.is_empty());
    }
    let menu = client.menu(&id).await;
    let partial = menu
        .candidates
        .iter()
        .position(|c| c.text == "你好")
        .unwrap();
    assert!(client.select(&id, partial as i32).await);
    assert!(client.commit(&id).await.is_empty());
    let ctx = client.context(&id).await;
    // QQ separates syllables with apostrophes; Sogou does not.
    assert_eq!(
        ctx.composition.unwrap().preedit.replace('\'', ""),
        "你好shijie"
    );
    assert_eq!(ctx.menu.unwrap().candidates[0].text, "世界");
    assert!(client.select(&id, 0).await);
    committed(&mut client, &id, "你好世界").await;
    client.close(&id).await;
}

#[tokio::test]
#[ignore = "requires an isolated Sogou 16.11 UI-less TSF host"]
async fn repeated_edits_keep_one_live_composition() {
    let mut client = Client::connect().await;
    let id = client.open().await;
    let word = "nihao";
    client.key(&id, key::n).await;
    composing(&mut client, &id, "n").await;
    for (i, ch) in word.bytes().enumerate().skip(1) {
        for _ in 0..100 {
            client.key(&id, ch.into()).await;
            composing(&mut client, &id, &word[..=i]).await;
            let down = client.event(&id, key::BackSpace, 0).await;
            assert!(down.accepted && down.request_release && !down.session_expired);
            composing(&mut client, &id, &word[..i]).await;
            let up = client.event(&id, key::BackSpace, 1 << 30).await;
            assert!(!up.request_release && !up.session_expired);
        }
        client.key(&id, ch.into()).await;
        composing(&mut client, &id, &word[..=i]).await;
    }
    for _ in 0..500 {
        composing(&mut client, &id, word).await;
    }
    client.key(&id, key::space).await;
    committed(&mut client, &id, "你好").await;
    client.close(&id).await;
}

// The supervisor owns the processes. Never persist tokens or let the client
// terminate a listener. A checkpoint is acknowledged only after its action.
fn checkpoint(stage: &str) {
    println!("\ncheckpoint {stage}");
    io::stdout().flush().unwrap();
    let mut line = String::new();
    io::stdin().read_line(&mut line).unwrap();
    assert_eq!(line.trim(), stage);
}

async fn assert_inactive(client: &mut Client, id: &str, foreign: bool) {
    let result = client.event(id, key::i, 0).await;
    assert!(!result.accepted && !result.request_release);
    // Only a foreign or malformed token proves rejection before dispatch.
    if foreign {
        assert!(result.session_expired);
    }
    assert_eq!(client.context(id).await, RimeContextProto::default());
    assert!(client.commit(id).await.is_empty());
    assert!(!client.select(id, 0).await);
    client.close(id).await;
}

#[tokio::test]
#[ignore = "requires the private test supervisor in tests/lifecycle/run.py"]
async fn restart_and_empty_turnover() {
    assert_eq!(std::env::var("IME_TEST_SUPERVISED").as_deref(), Ok("1"));
    let mut client = Client::connect().await;
    let old_a = client.open().await;
    let old_b = client.open().await;
    assert_ne!(old_a, old_b);
    for (id, word) in [(&old_a, "s"), (&old_b, "n")] {
        client.type_word(id, word).await;
        composing(&mut client, id, word).await;
    }
    checkpoint("restart");
    drop(client);
    let mut client = Client::connect().await;
    let a = client.open().await;
    let b = client.open().await;
    assert_ne!(a, b);
    for id in [&a, &b] {
        assert_ne!(id, &old_a);
        assert_ne!(id, &old_b);
        assert_eq!(client.context(id).await, RimeContextProto::default());
        assert!(client.commit(id).await.is_empty());
    }
    client.type_word(&b, "shi").await;
    client.key(&a, key::n).await;
    checkpoint("composing");
    let invalid_ids = [
        old_a.as_str(),
        "1",
        "01",
        "+1",
        "0",
        "4294967297",
        "18446744073709551617",
    ];
    for invalid in invalid_ids {
        assert_inactive(&mut client, invalid, true).await;
        composing(&mut client, &a, "n").await;
    }
    client.type_word(&a, "ihao ").await;
    for invalid in invalid_ids {
        assert!(client.commit(invalid).await.is_empty());
    }
    committed(&mut client, &a, "你好").await;
    assert_inactive(&mut client, &old_b, true).await;
    composing(&mut client, &b, "shi").await;
    client.type_word(&b, "jie ").await;
    assert!(client.commit(&old_b).await.is_empty());
    committed(&mut client, &b, "世界").await;
    client.close(&a).await;
    client.close(&b).await;

    let mut ids = std::collections::HashSet::from([old_a, old_b, a, b]);
    for i in 1..=1000 {
        let id = client.open().await;
        client.close(&id).await;
        if matches!(i, 200 | 600 | 1000) {
            checkpoint(&i.to_string());
            assert_inactive(&mut client, &id, false).await;
        }
        assert!(ids.insert(id), "reused ID at open {i}");
    }
}
