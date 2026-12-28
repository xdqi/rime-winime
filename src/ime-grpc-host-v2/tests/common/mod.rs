use ime_grpc_host_v2::proto::rime_service_v2::{
    rime_service_client::RimeServiceClient, GetCommitResponse,
};
use tonic::transport::Channel;

pub async fn connect() -> RimeServiceClient<Channel> {
    // Never default to a port that may belong to a live service.
    let addr = std::env::var("GRPC_SERVER_ADDR")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .expect("set GRPC_SERVER_ADDR to the HTTP URI of an isolated test host");
    RimeServiceClient::connect(addr)
        .await
        .expect("could not connect to the test host")
}

pub fn commit_text(reply: GetCommitResponse) -> Option<String> {
    // Rime checks has_commit. A text-only comparison can hide a broken flag.
    assert_eq!(reply.has_commit, !reply.commit_text.is_empty());
    reply.has_commit.then_some(reply.commit_text)
}
