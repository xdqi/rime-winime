#include "grpc_client.h"
#include <algorithm>
#include <atomic>
#include <chrono>
#include <grpcpp/grpcpp.h>
#include "rime_service.grpc.pb.h"
#ifdef WEASEL_HVSOCK
#include "HvSocketChannel.h"
#endif

namespace rime {

using namespace rime::service::v2;
using grpc::ClientContext;
using grpc::Status;

// --- Per-address instance pool ---
static std::mutex& GetPoolMutex() {
    static std::mutex mu;
    return mu;
}
static std::unordered_map<std::string, std::shared_ptr<GrpcImeClientV2>>& GetPool() {
    static std::unordered_map<std::string, std::shared_ptr<GrpcImeClientV2>> pool;
    return pool;
}

std::shared_ptr<GrpcImeClientV2> GrpcImeClientV2::GetOrCreate(
    const std::string& target_address, int timeout_ms) {
    std::lock_guard<std::mutex> lock(GetPoolMutex());
    auto& pool = GetPool();
    auto it = pool.find(target_address);
    if (it != pool.end()) {
        return it->second;
    }
    auto client = std::make_shared<GrpcImeClientV2>(target_address, timeout_ms);
    pool[target_address] = client;
    return client;
}

std::shared_ptr<GrpcImeClientV2> GrpcImeClientV2::Find(
    const std::string& target_address) {
    std::lock_guard<std::mutex> lock(GetPoolMutex());
    auto& pool = GetPool();
    auto it = pool.find(target_address);
    return (it != pool.end()) ? it->second : nullptr;
}

void GrpcImeClientV2::ShutdownAll() {
    std::lock_guard<std::mutex> lock(GetPoolMutex());
    auto& pool = GetPool();
    for (auto& [addr, client] : pool) {
        if (client) client->Shutdown();
    }
    pool.clear();
}

struct GrpcImeClientV2::Transport {
  explicit Transport(const std::string& target) {
    // Never pass a Hyper-V address (even a malformed one) to a DNS resolver.
    if (target.compare(0, 7, "hvsock:") == 0) {
#ifdef WEASEL_HVSOCK
      hv = std::make_unique<weasel::HvSocketClient<RimeService>>(target);
#endif
      return;
    }
    channel = grpc::CreateChannel(target, grpc::InsecureChannelCredentials());
    tcp = RimeService::NewStub(channel);
  }

  // An idle synchronous channel may still report READY after peer shutdown.
  // Poll for a pending disconnect before starting the next RPC, not after a
  // failed write. A deadline of now can expire before the socket is polled
  // on gRPC++ 1.51. Allow one millisecond only after an idle interval and
  // respect the RPC deadline. Never retry based on channel state.
  void PollAfterIdle(const ClientContext& context) {
    using namespace std::chrono;
    const auto now = duration_cast<milliseconds>(
        steady_clock::now().time_since_epoch());
    const milliseconds previous(
        last_call_ms.exchange(now.count(), std::memory_order_relaxed));
    if (previous.count() && now - previous >= milliseconds(250))
      channel->WaitForStateChange(
          GRPC_CHANNEL_READY,
          (std::min)(context.deadline(), system_clock::now() + milliseconds(1)));
  }

  std::atomic<int64_t> last_call_ms{0};
  std::shared_ptr<grpc::Channel> channel;
  std::unique_ptr<RimeService::Stub> tcp;
#ifdef WEASEL_HVSOCK
  std::unique_ptr<weasel::HvSocketClient<RimeService>> hv;
#endif
};

GrpcImeClientV2::GrpcImeClientV2(const std::string& target_address, int timeout_ms)
    : transport_(std::make_shared<Transport>(target_address)),
      target_address_(target_address), timeout_ms_(timeout_ms) {}

template <class Method, class Request, class Response>
Status GrpcImeClientV2::Call(Method method, ClientContext* context,
                             const Request& request, Response* response) {
  auto transport = std::atomic_load(&transport_);
  if (transport && transport->tcp) {
    transport->PollAfterIdle(*context);
    return ((*transport->tcp).*method)(context, request, response);
  }
#ifdef WEASEL_HVSOCK
  if (transport && transport->hv)
    return transport->hv->Call(method, context, request, response);
#endif
  return {grpc::StatusCode::UNAVAILABLE, "RPC transport unavailable"};
}

void GrpcImeClientV2::SetupClientContext(grpc::ClientContext* context) {
    if (timeout_ms_ > 0) {
        context->set_deadline(std::chrono::system_clock::now() + std::chrono::milliseconds(timeout_ms_));
    }
}
bool GrpcImeClientV2::HasSession(uintptr_t session_id) {
  std::lock_guard<std::mutex> lock(mutex_);
  return sessions_.find(session_id) != sessions_.end();
}

std::string GrpcImeClientV2::FindSession(uintptr_t session_id) {
  std::lock_guard<std::mutex> lock(mutex_);
  auto it = sessions_.find(session_id);
  return (it != sessions_.end()) ? it->second : std::string();
}

void GrpcImeClientV2::Shutdown() {
  std::lock_guard<std::mutex> lock(mutex_);
  if (!std::atomic_load(&transport_)) return;  // already shut down
  for (const auto& pair : sessions_) {
    ClientContext context;
    SetupClientContext(&context);
    DestroySessionRequest req;
    req.set_session_id(pair.second);
    DestroySessionResponse resp;
    Call(&RimeService::Stub::DestroySession, &context, req, &resp);
  }
  sessions_.clear();
  std::atomic_store(&transport_, std::shared_ptr<Transport>{});
}

GrpcImeClientV2::~GrpcImeClientV2() {
  // During DLL unload gRPC threads are already dead; any RPC here
  // would deadlock on the IOCP.  Only do safe, non-blocking cleanup.
  sessions_.clear();
  transport_.reset();
}

bool GrpcImeClientV2::OpenSession(uintptr_t session_id,
                                  const std::string& schema_id) {
  ClientContext context;
  SetupClientContext(&context);
  OpenSessionRequest req;
  req.set_schema_id(schema_id);
  OpenSessionResponse resp;

  Status status = Call(&RimeService::Stub::OpenSession, &context, req, &resp);
  if (status.ok() && !resp.session_id().empty()) {
    std::lock_guard<std::mutex> lock(mutex_);
    sessions_[session_id] = resp.session_id();
    return true;
  }
  return false;
}

void GrpcImeClientV2::DestroySession(uintptr_t session_id) {
  std::string my_session;
  {
    std::lock_guard<std::mutex> lock(mutex_);
    auto it = sessions_.find(session_id);
    if (it != sessions_.end()) {
      my_session = it->second;
      sessions_.erase(it);
    }
  }

  if (!my_session.empty()) {
    ClientContext context;
    SetupClientContext(&context);
    DestroySessionRequest req;
    req.set_session_id(my_session);
    DestroySessionResponse resp;
    Call(&RimeService::Stub::DestroySession, &context, req, &resp);
  }
}

bool GrpcImeClientV2::ProcessKey(uintptr_t session_id, int keycode, int mask) {
  return ProcessKey(session_id, keycode, mask, nullptr);
}

bool GrpcImeClientV2::ProcessKey(uintptr_t session_id, int keycode, int mask,
                                  bool* request_release, bool* session_expired) {
  if (session_expired) *session_expired = false;
  if (request_release) *request_release = false;
  std::string my_session = FindSession(session_id);
  if (my_session.empty()) {
    return false;
  }

  ClientContext context;
  SetupClientContext(&context);
  ProcessKeyRequest req;
  req.set_session_id(my_session);

  auto* ke = req.mutable_key_event();
  ke->set_keycode(keycode);
  ke->set_modifier(mask);

  ProcessKeyResponse resp;
  Status status = Call(&RimeService::Stub::ProcessKey, &context, req, &resp);

  if (status.ok()) {
    if (resp.session_id() == my_session) {
      if (request_release && resp.accepted())
        *request_release = resp.request_release();
      if (session_expired && resp.session_expired() && !resp.accepted() &&
          !resp.request_release()) {
        // Invalidate only the token we sent. A late reply must never retire
        // a replacement mapping or authorize opening another one over it.
        std::lock_guard<std::mutex> lock(mutex_);
        auto it = sessions_.find(session_id);
        if (it != sessions_.end() && it->second == my_session) {
          sessions_.erase(it);
          *session_expired = true;
        }
      }
    }
    return resp.accepted();
  }
  return false;
}

bool GrpcImeClientV2::GetContext(uintptr_t session_id, RimeContextProto* out_context) {
  std::string my_session = FindSession(session_id);
  if (my_session.empty() || !out_context) {
    return false;
  }

  ClientContext context;
  SetupClientContext(&context);
  GetContextRequest req;
  req.set_session_id(my_session);

  GetContextResponse resp;
  Status status = Call(&RimeService::Stub::GetContext, &context, req, &resp);

  if (status.ok() && resp.has_context()) {
    *out_context = resp.context();
    return true;
  }
  return false;
}

bool GrpcImeClientV2::GetCommit(uintptr_t session_id, std::string* out_commit) {
  std::string my_session = FindSession(session_id);
  if (my_session.empty() || !out_commit) {
    return false;
  }

  ClientContext context;
  SetupClientContext(&context);
  GetCommitRequest req;
  req.set_session_id(my_session);

  GetCommitResponse resp;
  Status status = Call(&RimeService::Stub::GetCommit, &context, req, &resp);

  if (status.ok() && resp.has_commit()) {
    *out_commit = resp.commit_text();
    return true;
  }
  return false;
}

bool GrpcImeClientV2::SelectCandidateOnCurrentPage(uintptr_t session_id, int index) {
  std::string my_session = FindSession(session_id);
  if (my_session.empty()) {
    return false;
  }

  grpc::ClientContext context;
  SetupClientContext(&context);
  service::v2::SelectCandidateRequest req;
  req.set_session_id(my_session);
  req.set_index(index);

  service::v2::SelectCandidateResponse resp;
  grpc::Status status = Call(&RimeService::Stub::SelectCandidateOnCurrentPage, &context, req, &resp);

  if (status.ok()) {
    return resp.success();
  }
  return false;
}

bool GrpcImeClientV2::SelectCandidate(uintptr_t session_id, int index) {
  return SelectCandidateOnCurrentPage(session_id, index);
}

} // namespace rime
