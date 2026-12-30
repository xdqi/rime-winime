pub mod backend;
pub mod proto {
    // Tonic fixes generated RPC signatures to Result<_, Status>.
    #[allow(clippy::result_large_err)]
    pub mod rime_service_v2 {
        tonic::include_proto!("rime.service.v2");
    }
}

#[cfg(all(windows, feature = "imm-backend"))]
pub mod win_imm;

#[cfg(windows)]
pub mod win_tsf;

#[cfg(windows)]
pub mod win_keymap;

#[cfg(windows)]
pub mod win_model;

#[cfg(windows)]
mod win_rpc;

#[cfg(windows)]
pub mod win_backend;

pub mod server;
mod session_id;
