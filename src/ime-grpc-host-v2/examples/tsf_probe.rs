//! Exercise a running TSF gRPC host. `cargo run --example tsf_probe -- ni 'nihao ' nihao2`.
//! `<` is Backspace, `!` is Escape. `--commits` checks the Sogou 16.11 commit cases;
//! `--strict` additionally requires preedit, candidates and agreement with the selected item.
use ime_grpc_host_v2::proto::rime_service_v2::{
    rime_service_client::RimeServiceClient, DestroySessionRequest, GetCommitRequest,
    GetContextRequest, KeyEvent, OpenSessionRequest, ProcessKeyRequest,
};
use std::time::Duration;

// Compare the TIP's display labels to actual output; never derive output from labels.
// Sogou pads labels with a space and abbreviates the version entry to its first line.
fn matches_display(label: &str, output: &str) -> bool {
    if label == output {
        return true;
    }
    let label = label.strip_suffix(' ').unwrap_or(label);
    label == output || (output.contains('\n') && label.strip_suffix('…') == output.lines().next())
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let strict = args.first().is_some_and(|a| a == "--strict");
    let check_commits = strict || args.first().is_some_and(|a| a == "--commits");
    if check_commits {
        args.remove(0);
    }
    if args.is_empty() {
        args = ["nihao ", "nihao2", "ni<!", "nihao shijie ", "banben2"]
            .map(String::from)
            .into();
    }
    let mut client = RimeServiceClient::connect("http://127.0.0.1:50051").await?;
    let mut failed = false;
    for keys in args {
        let session_id = client
            .open_session(OpenSessionRequest::default())
            .await?
            .into_inner()
            .session_id;
        println!("session={session_id} keys={keys:?}");
        let mut previous = Vec::<String>::new();
        let mut spelling = String::new();
        for k in keys.chars() {
            let keycode = match k {
                '<' => xkeysym::key::BackSpace,
                '!' => xkeysym::key::Escape,
                '\r' | '\n' => xkeysym::key::Return,
                _ => k as u32,
            };
            let mut accepted = false;
            for modifier in [0, 1 << 30] {
                let response = client
                    .process_key(ProcessKeyRequest {
                        session_id: session_id.clone(),
                        key_event: Some(KeyEvent { keycode, modifier }),
                    })
                    .await?
                    .into_inner();
                if modifier == 0 {
                    accepted = response.accepted;
                }
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
            let context = client
                .get_context(GetContextRequest {
                    session_id: session_id.clone(),
                })
                .await?
                .into_inner()
                .context
                .unwrap_or_default();
            let preedit = context.composition.unwrap_or_default().preedit;
            let candidates: Vec<_> = context
                .menu
                .unwrap_or_default()
                .candidates
                .into_iter()
                .map(|c| c.text)
                .collect();
            let request = GetCommitRequest {
                session_id: session_id.clone(),
            };
            let commit = client.get_commit(request.clone()).await?.into_inner();
            println!("{k:?} accepted={accepted} preedit={preedit:?} candidates={candidates:?} commit={:?}", commit.commit_text);
            if check_commits {
                match k {
                    ' ' | '2' | '!' => spelling.clear(),
                    '<' => {
                        spelling.pop();
                    }
                    _ => spelling.push(k),
                }
                let ok = match k {
                    ' ' | '2' => {
                        let index = usize::from(k == '2');
                        let expected = match (keys.as_str(), k) {
                            ("nihao ", ' ') => commit.commit_text == "你好",
                            ("banben2", '2') => commit.commit_text.lines().count() >= 3,
                            _ => !commit.commit_text.is_empty(),
                        };
                        let replay = client.get_commit(request).await?.into_inner();
                        expected
                            && commit.has_commit
                            && preedit.is_empty()
                            && candidates.is_empty()
                            && (!strict
                                || previous.get(index).is_some_and(|label| {
                                    matches_display(label, &commit.commit_text)
                                }))
                            && !replay.has_commit
                            && replay.commit_text.is_empty()
                    }
                    '!' => preedit.is_empty() && candidates.is_empty() && !commit.has_commit,
                    _ => {
                        !commit.has_commit
                            && (!strict || (preedit == spelling && !candidates.is_empty()))
                    }
                };
                if !ok || !accepted {
                    eprintln!("failed: sequence={keys:?} key={k:?}");
                    failed = true;
                }
            }
            previous = candidates;
        }
        client
            .destroy_session(DestroySessionRequest { session_id })
            .await?;
    }
    if failed {
        return Err("TSF input regression".into());
    }
    Ok(())
}
