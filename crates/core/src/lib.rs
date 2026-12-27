pub mod asr;
pub mod audio;
pub mod audit;
pub mod config;
pub mod injector;
pub mod polisher;
pub mod state_machine;

#[allow(deprecated)]
pub fn init_tls_provider() {
    let _ = rustls::crypto::ring::default_provider().install_default();
}
