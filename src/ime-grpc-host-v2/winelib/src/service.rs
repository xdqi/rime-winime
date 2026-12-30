//! The reactor owns all gRPC messages. No API here can call Windows.
use crate::proto::rime_service_v2::{rime_service_server::RimeService, *};
use crate::queue::{AdmissionError, Command, Error, Queue, Reply};
use crate::session_id::SessionIds;
use tonic::{Code, Request, Response, Status};

pub struct Service {
    queue: Queue,
    ids: SessionIds,
}

// Keep tonic's metadata and details out of the internal command result.
struct CallError(Code, &'static str);
const UNEXPECTED: CallError = CallError(Code::Internal, "unexpected IME reply");
const UNAVAILABLE: CallError = CallError(Code::Unavailable, "IME owner stopped");

impl From<CallError> for Status {
    fn from(error: CallError) -> Self {
        Self::new(error.0, error.1)
    }
}

impl Service {
    pub fn new(queue: Queue) -> Self {
        Self {
            queue,
            ids: SessionIds::new(),
        }
    }

    async fn call(&self, cmd: Command) -> Result<Reply, CallError> {
        let rx = self.queue.submit(cmd).map_err(|e| match e {
            AdmissionError::Full => CallError(Code::ResourceExhausted, "IME queue full"),
            AdmissionError::Closed => UNAVAILABLE,
        })?;
        match rx.await.map_err(|_| UNAVAILABLE)?.accept() {
            Ok(reply) => Ok(reply),
            Err(Error::UnknownSession) => match cmd {
                Command::Key(..) => Ok(Reply::Key {
                    accepted: false,
                    request_release: false,
                }),
                Command::Select(..) => Ok(Reply::Flag(false)),
                Command::Close(_) => Ok(Reply::Flag(true)),
                Command::Commit(_) => Ok(Reply::Commit(None)),
                Command::Context(_) => Ok(Reply::Context(Default::default())),
                Command::Open => Err(UNEXPECTED),
            },
            Err(Error::Failed) if cmd == Command::Open => {
                Err(CallError(Code::Internal, "Failed to open session"))
            }
            Err(Error::Unacked) => Err(CallError(
                Code::FailedPrecondition,
                "read pending commit first",
            )),
            Err(Error::Rejected) => Err(CallError(Code::Internal, "snapshot not accepted")),
            Err(_) => Err(UNAVAILABLE),
        }
    }

    async fn flag(&self, cmd: Command) -> Result<bool, CallError> {
        match self.call(cmd).await? {
            Reply::Flag(value) => Ok(value),
            _ => Err(UNEXPECTED),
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
            return Err(UNEXPECTED.into());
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
            return Err(UNEXPECTED.into());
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
        let Reply::Context(context) = self
            .call(Command::Context(self.ids.decode(&session_id)))
            .await?
        else {
            return Err(UNEXPECTED.into());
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
        let Reply::Commit(text) = self
            .call(Command::Commit(self.ids.decode(&session_id)))
            .await?
        else {
            return Err(UNEXPECTED.into());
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
