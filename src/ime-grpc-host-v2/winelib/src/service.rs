//! The reactor owns all gRPC messages. No API here can call Windows.
use crate::proto::rime_service_v2::{rime_service_server::RimeService, *};
use crate::queue::{AdmissionError, Command, Queue, Reply};
use crate::receive::Owned;
use crate::session_id::SessionIds;
use ime_companion_abi as abi;
use tonic::{Request, Response, Status};

pub struct Service {
    queue: Queue,
    ids: SessionIds,
}

fn unexpected() -> Status {
    Status::internal("unexpected companion reply")
}

impl Service {
    pub fn new(queue: Queue) -> Self {
        Self {
            queue,
            ids: SessionIds::new(),
        }
    }

    async fn call(&self, cmd: Command) -> Result<Reply, Status> {
        let unavailable = || Status::unavailable("IME owner stopped");
        let rx = self.queue.submit(cmd).map_err(|e| match e {
            AdmissionError::Full => Status::resource_exhausted("IME queue full"),
            AdmissionError::Closed => unavailable(),
        })?;
        match rx.await.map_err(|_| unavailable())?.accept() {
            Ok(reply) => Ok(reply),
            Err(abi::UNKNOWN_SESSION) => match cmd {
                Command::Key(..) => Ok(Reply::Key {
                    accepted: false,
                    request_release: false,
                }),
                Command::Select(..) => Ok(Reply::Flag(false)),
                Command::Close(_) => Ok(Reply::Flag(true)),
                Command::Commit(_) => Ok(Reply::Snapshot(Owned::Commit(None))),
                Command::Context(_) => Ok(Reply::Snapshot(Owned::Context(Default::default()))),
                Command::Open => Err(unexpected()),
            },
            Err(abi::FAILED) if cmd == Command::Open => {
                Err(Status::internal("Failed to open session"))
            }
            Err(abi::UNACKED) => Err(Status::failed_precondition("read pending commit first")),
            Err(abi::REJECTED) => Err(Status::internal("snapshot not accepted")),
            Err(_) => Err(unavailable()),
        }
    }

    async fn flag(&self, cmd: Command) -> Result<bool, Status> {
        match self.call(cmd).await? {
            Reply::Flag(value) => Ok(value),
            _ => Err(unexpected()),
        }
    }
}

#[tonic::async_trait]
impl RimeService for Service {
    async fn open_session(
        &self,
        _: Request<OpenSessionRequest>,
    ) -> Result<Response<OpenSessionResponse>, Status> {
        let Reply::Opened(session) = self.call(Command::Open).await? else {
            return Err(unexpected());
        };
        Ok(Response::new(OpenSessionResponse {
            session_id: self.ids.encode(session),
        }))
    }

    async fn process_key(
        &self,
        request: Request<ProcessKeyRequest>,
    ) -> Result<Response<ProcessKeyResponse>, Status> {
        let req = request.into_inner();
        let key = req
            .key_event
            .ok_or_else(|| Status::invalid_argument("Missing key_event"))?;
        let id = self.ids.decode(&req.session_id);
        let Reply::Key {
            accepted,
            request_release,
        } = self.call(Command::Key(id, (&key).into())).await?
        else {
            return Err(unexpected());
        };
        Ok(Response::new(ProcessKeyResponse {
            session_id: req.session_id,
            accepted,
            request_release,
            session_expired: id == 0,
        }))
    }

    async fn get_context(
        &self,
        request: Request<GetContextRequest>,
    ) -> Result<Response<GetContextResponse>, Status> {
        let session_id = request.into_inner().session_id;
        let Reply::Snapshot(Owned::Context(context)) = self
            .call(Command::Context(self.ids.decode(&session_id)))
            .await?
        else {
            return Err(unexpected());
        };
        Ok(Response::new(GetContextResponse {
            session_id,
            context: Some(context.into()),
        }))
    }

    async fn get_commit(
        &self,
        request: Request<GetCommitRequest>,
    ) -> Result<Response<GetCommitResponse>, Status> {
        let session_id = request.into_inner().session_id;
        let Reply::Snapshot(Owned::Commit(text)) = self
            .call(Command::Commit(self.ids.decode(&session_id)))
            .await?
        else {
            return Err(unexpected());
        };
        Ok(Response::new(GetCommitResponse {
            session_id,
            has_commit: text.is_some(),
            commit_text: text.unwrap_or_default(),
        }))
    }

    async fn destroy_session(
        &self,
        request: Request<DestroySessionRequest>,
    ) -> Result<Response<DestroySessionResponse>, Status> {
        let success = self
            .flag(Command::Close(
                self.ids.decode(&request.into_inner().session_id),
            ))
            .await?;
        Ok(Response::new(DestroySessionResponse { success }))
    }

    async fn select_candidate_on_current_page(
        &self,
        request: Request<SelectCandidateRequest>,
    ) -> Result<Response<SelectCandidateResponse>, Status> {
        let req = request.into_inner();
        let index = u32::try_from(req.index)
            .map_err(|_| Status::invalid_argument("negative candidate index"))?;
        let success = self
            .flag(Command::Select(self.ids.decode(&req.session_id), index))
            .await?;
        Ok(Response::new(SelectCandidateResponse { success }))
    }
}
