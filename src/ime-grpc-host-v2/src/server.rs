use crate::backend::RimeBackend;
use crate::proto::rime_service_v2::{
    rime_service_server::RimeService, DestroySessionRequest, DestroySessionResponse,
    GetCommitRequest, GetCommitResponse, GetContextRequest, GetContextResponse, OpenSessionRequest,
    OpenSessionResponse, ProcessKeyRequest, ProcessKeyResponse, SelectCandidateRequest,
    SelectCandidateResponse,
};
use crate::session_id::SessionIds;
use std::sync::Arc;
use tokio::sync::Mutex;
use tonic::{Request, Response, Status};

pub struct RimeServerImpl {
    ids: SessionIds,
    backend: Arc<Mutex<Box<dyn RimeBackend>>>,
}

impl RimeServerImpl {
    pub fn new(backend: Box<dyn RimeBackend>) -> Self {
        Self {
            ids: SessionIds::new(),
            backend: Arc::new(Mutex::new(backend)),
        }
    }
}

#[tonic::async_trait]
impl RimeService for RimeServerImpl {
    async fn open_session(
        &self,
        _request: Request<OpenSessionRequest>,
    ) -> Result<Response<OpenSessionResponse>, Status> {
        let mut backend = self.backend.lock().await;
        if let Some(id) = backend.open_session().await {
            Ok(Response::new(OpenSessionResponse {
                session_id: self.ids.encode(id),
            }))
        } else {
            Err(Status::internal("Failed to open session"))
        }
    }

    async fn process_key(
        &self,
        request: Request<ProcessKeyRequest>,
    ) -> Result<Response<ProcessKeyResponse>, Status> {
        let req = request.into_inner();
        let session_id = self.ids.decode(&req.session_id);
        let mut backend = self.backend.lock().await;

        if let Some(key_event) = req.key_event {
            let accepted = session_id != 0 && backend.process_key(session_id, &key_event).await;

            Ok(Response::new(ProcessKeyResponse {
                session_id: req.session_id,
                accepted,
                session_expired: session_id == 0,
                request_release: accepted && backend.request_release(&key_event),
            }))
        } else {
            Err(Status::invalid_argument("Missing key_event"))
        }
    }

    async fn get_context(
        &self,
        request: Request<GetContextRequest>,
    ) -> Result<Response<GetContextResponse>, Status> {
        let req = request.into_inner();
        let session_id = self.ids.decode(&req.session_id);
        let mut backend = self.backend.lock().await;

        let context = if session_id == 0 {
            Default::default()
        } else {
            backend.get_context(session_id).await
        };
        Ok(Response::new(GetContextResponse {
            session_id: req.session_id,
            context: Some(context),
        }))
    }

    async fn get_commit(
        &self,
        request: Request<GetCommitRequest>,
    ) -> Result<Response<GetCommitResponse>, Status> {
        let req = request.into_inner();
        let session_id = self.ids.decode(&req.session_id);
        let mut backend = self.backend.lock().await;

        let commit = if session_id == 0 {
            None
        } else {
            backend.get_commit(session_id).await
        };

        Ok(Response::new(GetCommitResponse {
            session_id: req.session_id,
            has_commit: commit.is_some(),
            commit_text: commit.unwrap_or_default(),
        }))
    }

    async fn destroy_session(
        &self,
        request: Request<DestroySessionRequest>,
    ) -> Result<Response<DestroySessionResponse>, Status> {
        let req = request.into_inner();
        let session_id = self.ids.decode(&req.session_id);
        let mut backend = self.backend.lock().await;

        if session_id != 0 {
            backend.destroy_session(session_id).await;
        }

        Ok(Response::new(DestroySessionResponse { success: true }))
    }

    async fn select_candidate_on_current_page(
        &self,
        request: Request<SelectCandidateRequest>,
    ) -> Result<Response<SelectCandidateResponse>, Status> {
        let req = request.into_inner();
        let session_id = self.ids.decode(&req.session_id);
        let index = usize::try_from(req.index)
            .map_err(|_| Status::invalid_argument("negative candidate index"))?;
        let mut backend = self.backend.lock().await;

        let success = session_id != 0 && backend.select_candidate(session_id, index).await;

        Ok(Response::new(SelectCandidateResponse { success }))
    }
}
