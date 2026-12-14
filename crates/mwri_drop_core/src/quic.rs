//! QUIC transport (`--transport quic`).
//!
//! QUIC carries exactly the same frames as TCP: one bidirectional stream for
//! the control channel (handshake, manifest, final verification) and N more for
//! disjoint chunk sets. Nothing about the protocol changes; only the plumbing
//! that moves bytes does.
//!
//! ## Authentication
//!
//! QUIC normally authenticates the server with a certificate chain. There is no
//! PKI on a home LAN, and inventing one would be security theatre, so the
//! receiver's certificate is self-signed and ephemeral, and the client accepts
//! it without verification.
//!
//! That is deliberate and it is safe **because TLS is not what authenticates
//! this protocol**. The pairing code runs SPAKE2 inside the control stream and
//! the confirmation tags are exchanged there; a party without the code cannot
//! complete the handshake no matter how valid its certificate. What TLS would
//! add is defence against a passive observer reading file contents — which this
//! protocol does not provide for TCP either (see `docs/SECURITY.md`).
//!
//! One difference is worth stating plainly: unlike TCP, QUIC *does* encrypt the
//! payload, so a passive observer sees ciphertext rather than file bytes. That
//! is a genuine improvement over the TCP path, and it arrives for free.

use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use quinn::crypto::rustls::{QuicClientConfig, QuicServerConfig};
use rustls::pki_types::{CertificateDer, PrivatePkcs8KeyDer, ServerName, UnixTime};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::error::{Error, Result};
use crate::transfer::{
    self, Progress, ReceiveConfig, ReceiveReport, SendConfig, SendReport, SourceFile,
};

/// ALPN identifier so a QUIC endpoint only speaks to another mwri-drop.
const ALPN: &[u8] = b"mwridrop/1";

/// Name placed in the self-signed certificate. It is never validated, so it
/// only has to be a valid DNS name.
const CERT_NAME: &str = "mwri-drop.local";

// ------------------------------------------------------------------ bridge

/// A QUIC bidirectional stream presented as one readable *and* writable object,
/// which is what the shared transfer code expects.
struct BiStream {
    send: quinn::SendStream,
    recv: quinn::RecvStream,
}

impl AsyncRead for BiStream {
    fn poll_read(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.recv).poll_read(cx, buf)
    }
}

impl AsyncWrite for BiStream {
    fn poll_write(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
        buf: &[u8],
    ) -> std::task::Poll<std::io::Result<usize>> {
        // quinn reports its own write error type; the shared transfer code only
        // needs something that behaves like std::io::Error.
        match std::pin::Pin::new(&mut self.send).poll_write(cx, buf) {
            std::task::Poll::Ready(Ok(n)) => std::task::Poll::Ready(Ok(n)),
            std::task::Poll::Ready(Err(e)) => {
                std::task::Poll::Ready(Err(std::io::Error::other(format!("quic write: {e}"))))
            }
            std::task::Poll::Pending => std::task::Poll::Pending,
        }
    }

    fn poll_flush(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.send).poll_flush(cx)
    }

    fn poll_shutdown(
        mut self: std::pin::Pin<&mut Self>,
        cx: &mut std::task::Context<'_>,
    ) -> std::task::Poll<std::io::Result<()>> {
        std::pin::Pin::new(&mut self.send).poll_shutdown(cx)
    }
}

/// Accept any certificate.
///
/// See the module documentation: authentication is the SPAKE2 pairing code on
/// the control stream, not the certificate chain. Refusing to verify here is
/// honest about that rather than pretending a self-signed certificate proves
/// anything.
#[derive(Debug)]
struct AcceptAnyCert(Arc<rustls::crypto::CryptoProvider>);

impl rustls::client::danger::ServerCertVerifier for AcceptAnyCert {
    fn verify_server_cert(
        &self,
        _end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> std::result::Result<rustls::client::danger::ServerCertVerified, rustls::Error> {
        Ok(rustls::client::danger::ServerCertVerified::assertion())
    }

    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls12_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &rustls::DigitallySignedStruct,
    ) -> std::result::Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
        rustls::crypto::verify_tls13_signature(
            message,
            cert,
            dss,
            &self.0.signature_verification_algorithms,
        )
    }

    fn supported_verify_schemes(&self) -> Vec<rustls::SignatureScheme> {
        self.0.signature_verification_algorithms.supported_schemes()
    }
}

/// The crypto backend for rustls.
///
/// Uses `ring` rather than `aws-lc-rs` on purpose. `aws-lc-rs` needs `cmake`
/// and, for some targets, `nasm`, and it fails to link for
/// `aarch64-unknown-linux-musl`, which is a target this project ships. `ring`
/// cross-compiles everywhere we ship, and that matters more than a
/// post-quantum key exchange we do not use.
///
/// The `ring` accessor is deprecated in favour of `aws-lc-rs`, so the
/// attribute is scoped to this function with the reasoning attached, rather
/// than suppressed project-wide.
#[allow(deprecated)]
fn rustls_provider() -> rustls::crypto::CryptoProvider {
    rustls::crypto::ring::default_provider()
}
// ------------------------------------------------------------------ server

/// A bound QUIC receiver, holding the endpoint and the ephemeral certificate.
pub struct QuicReceiver {
    endpoint: quinn::Endpoint,
    local_addr: SocketAddr,
}

impl std::fmt::Debug for QuicReceiver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("QuicReceiver")
            .field("local_addr", &self.local_addr)
            .finish()
    }
}

impl QuicReceiver {
    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }
}

/// Generate an ephemeral self-signed certificate and bind a QUIC endpoint.
pub fn bind(addr: SocketAddr) -> Result<QuicReceiver> {
    let provider = rustls_provider();

    // Ephemeral: generated per process, never written to disk, never reused.
    let certified = rcgen::generate_simple_self_signed(vec![CERT_NAME.to_string()])
        .map_err(|e| Error::Other(format!("certificate generation failed: {e}")))?;

    let cert_der = CertificateDer::from(certified.cert.der().to_vec());
    let key_der = PrivatePkcs8KeyDer::from(certified.key_pair.serialize_der());

    let mut server_crypto = rustls::ServerConfig::builder_with_provider(Arc::new(provider))
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Other(format!("TLS config: {e}")))?
        .with_no_client_auth()
        .with_single_cert(vec![cert_der], key_der.into())
        .map_err(|e| Error::Other(format!("TLS certificate rejected: {e}")))?;
    server_crypto.alpn_protocols = vec![ALPN.to_vec()];

    let quic_server = QuicServerConfig::try_from(server_crypto)
        .map_err(|e| Error::Other(format!("QUIC server config: {e}")))?;
    let server_config = quinn::ServerConfig::with_crypto(Arc::new(quic_server));

    let endpoint = quinn::Endpoint::server(server_config, addr)
        .map_err(|e| Error::Other(format!("cannot bind QUIC endpoint on {addr}: {e}")))?;
    let local_addr = endpoint
        .local_addr()
        .map_err(|e| Error::Other(format!("QUIC local address: {e}")))?;

    Ok(QuicReceiver {
        endpoint,
        local_addr,
    })
}

/// Accept one transfer over QUIC and write it under `cfg.out_dir`.
pub async fn receive_on(
    receiver: QuicReceiver,
    cfg: ReceiveConfig,
    progress: Arc<Progress>,
    confirm: impl Fn(&transfer::ManifestMsg) -> bool + Send + Sync + 'static,
) -> Result<ReceiveReport> {
    let incoming = tokio::time::timeout(cfg.deadline, receiver.endpoint.accept())
        .await
        .map_err(|_| Error::Timeout(cfg.deadline))?
        .ok_or(Error::ConnectionClosed {
            stage: "quic accept",
        })?;

    let conn = tokio::time::timeout(cfg.deadline, incoming)
        .await
        .map_err(|_| Error::Timeout(cfg.deadline))?
        .map_err(|e| Error::Protocol(format!("QUIC handshake failed: {e}")))?;

    receive_conn(&conn, &cfg, progress, &confirm).await
}

/// Serve QUIC transfer after transfer until the process is interrupted.
///
/// Same contract as [`transfer::receive_loop`], which `--transport tcp` uses.
pub async fn receive_loop(
    receiver: QuicReceiver,
    cfg: ReceiveConfig,
    confirm: impl Fn(&transfer::ManifestMsg) -> bool + Send + Sync,
    mut on_result: impl FnMut(Result<ReceiveReport>),
) -> Result<()> {
    loop {
        // No deadline on an idle endpoint: a receiver that has been waiting
        // since lunch must not be declared timed out.
        let Some(incoming) = receiver.endpoint.accept().await else {
            return Err(Error::ConnectionClosed {
                stage: "quic accept",
            });
        };
        let result = match tokio::time::timeout(cfg.deadline, incoming).await {
            Ok(Ok(conn)) => {
                let progress = Progress::new(0, 0);
                receive_conn(&conn, &cfg, progress, &confirm).await
            }
            Ok(Err(e)) => Err(Error::Protocol(format!("QUIC handshake failed: {e}"))),
            Err(_) => Err(Error::Timeout(cfg.deadline)),
        };
        on_result(result);
    }
}

/// One transfer on a QUIC connection that is already established.
async fn receive_conn(
    conn: &quinn::Connection,
    cfg: &ReceiveConfig,
    progress: Arc<Progress>,
    confirm: &(impl Fn(&transfer::ManifestMsg) -> bool + Send + Sync),
) -> Result<ReceiveReport> {
    // The sender opens the control stream first; that ordering is part of the
    // transport contract, not of the wire format.
    let (send, recv) = tokio::time::timeout(cfg.deadline, conn.accept_bi())
        .await
        .map_err(|_| Error::Timeout(cfg.deadline))?
        .map_err(|e| Error::Protocol(format!("QUIC control stream: {e}")))?;
    let mut control = BiStream { send, recv };

    // No data port: QUIC streams live on this connection, so the sender is told
    // `data_port = 0` and ignores it.
    let session = match transfer::receiver_negotiate(&mut control, cfg, confirm, 0).await {
        Ok(s) => s,
        Err(e) => {
            // Negotiation already wrote the reason (an unwritable destination,
            // a refused manifest) - but a QUIC send stream that is dropped
            // instead of finished resets and discards it.
            finish_control_notice(&mut control, conn).await;
            return Err(e);
        }
    };
    let transfer::ReceiverSession { plan, token } = session;

    // ---- data phase ----
    let state = Arc::new(transfer::ReceiverState::new(plan).await?);
    let (write_tx, write_rx) = tokio::sync::mpsc::channel::<transfer::WriteJob>(1024);
    let writer_state = Arc::clone(&state);
    let writer = tokio::spawn(async move { transfer::writer_loop(writer_state, write_rx).await });

    let nstreams = cfg.streams.max(1);
    let mut tasks = Vec::new();
    for _ in 0..nstreams {
        let (send, recv) = tokio::time::timeout(cfg.deadline, conn.accept_bi())
            .await
            .map_err(|_| Error::Timeout(cfg.deadline))?
            .map_err(|e| Error::Protocol(format!("QUIC data stream: {e}")))?;
        let stream = BiStream { send, recv };
        let state = Arc::clone(&state);
        let write_tx = write_tx.clone();
        let deadline = cfg.deadline;
        let progress = Arc::clone(&progress);
        tasks.push(tokio::spawn(async move {
            transfer::receiver_stream(stream, token, state, write_tx, deadline, progress).await
        }));
    }
    drop(write_tx);

    // Same rule as the TCP path: drain everything before returning, so a failed
    // transfer cannot leave a writer mutating the destination behind it.
    let mut first_err: Option<Error> = None;
    for t in tasks {
        match t.await {
            Ok(Ok(())) => {}
            Ok(Err(e)) => {
                if first_err.is_none() {
                    first_err = Some(e);
                }
            }
            Err(join) => {
                if first_err.is_none() {
                    first_err = Some(Error::Other(format!("data stream task panicked: {join}")));
                }
            }
        }
    }
    if let Err(join) = writer.await {
        if first_err.is_none() {
            first_err = Some(Error::Other(format!("writer panicked: {join}")));
        }
    }
    if let Some(e) = first_err {
        // Same rule as the TCP path: a data-phase failure after the manifest
        // was acknowledged is announced, not just signalled by hanging up.
        transfer::send_error_notice(&mut control, &e).await;
        finish_control_notice(&mut control, conn).await;
        return Err(e);
    }

    let received = match transfer::receiver_verify(&mut control, &state, cfg).await {
        Ok(r) => r,
        Err(e) => {
            transfer::send_error_notice(&mut control, &e).await;
            finish_control_notice(&mut control, conn).await;
            return Err(e);
        }
    };
    let bytes_received = state.bytes_received();

    Ok(ReceiveReport {
        files: received,
        bytes_received,
    })
}

/// Make sure a notice written just before shutdown actually reaches the peer.
///
/// Dropping a `quinn::SendStream` resets it, which discards whatever the
/// connection had buffered but not sent — so an `ERROR` frame written on the
/// way out would be replaced by "connection lost" at the sender. `finish` marks
/// the stream complete, and the short wait gives the driver time to put the
/// bytes on the wire.
async fn finish_control_notice(control: &mut BiStream, conn: &quinn::Connection) {
    control.send.finish().ok();
    let _ = tokio::time::timeout(transfer::ERROR_NOTICE_DEADLINE, conn.closed()).await;
}

// ------------------------------------------------------------------ client

/// Send `files` to a receiver over QUIC.
pub async fn send_to(
    addr: SocketAddr,
    files: Vec<SourceFile>,
    cfg: SendConfig,
    progress: Arc<Progress>,
) -> Result<SendReport> {
    let provider = rustls_provider();

    let mut client_crypto = rustls::ClientConfig::builder_with_provider(Arc::new(provider.clone()))
        .with_safe_default_protocol_versions()
        .map_err(|e| Error::Other(format!("TLS config: {e}")))?
        .dangerous()
        .with_custom_certificate_verifier(Arc::new(AcceptAnyCert(Arc::new(provider))))
        .with_no_client_auth();
    client_crypto.alpn_protocols = vec![ALPN.to_vec()];

    let quic_client = QuicClientConfig::try_from(client_crypto)
        .map_err(|e| Error::Other(format!("QUIC client config: {e}")))?;
    let mut endpoint = quinn::Endpoint::client("0.0.0.0:0".parse().expect("valid bind address"))
        .map_err(|e| Error::Other(format!("cannot bind QUIC client: {e}")))?;
    endpoint.set_default_client_config(quinn::ClientConfig::new(Arc::new(quic_client)));

    let connecting = endpoint
        .connect(addr, CERT_NAME)
        .map_err(|e| Error::Other(format!("QUIC connect: {e}")))?;
    let conn = tokio::time::timeout(cfg.deadline, connecting)
        .await
        .map_err(|_| Error::Timeout(cfg.deadline))?
        .map_err(|e| Error::Protocol(format!("QUIC handshake failed: {e}")))?;

    // Control stream first: the receiver accepts it as the control channel.
    let (send, recv) = conn
        .open_bi()
        .await
        .map_err(|e| Error::Protocol(format!("QUIC control stream: {e}")))?;
    let mut control = BiStream { send, recv };

    let session = transfer::sender_negotiate(&mut control, &cfg, &files).await?;
    let transfer::SenderSession { mack, token, work } = session;

    // ---- data phase ----
    let nstreams = mack.streams.max(1);
    let work = Arc::new(work);
    let files = Arc::new(files);
    let token = Arc::new(token);
    let sent_counter = Arc::new(std::sync::atomic::AtomicU64::new(0));

    let mut handles = Vec::new();
    for stream_id in 0..nstreams {
        let work = Arc::clone(&work);
        let files = Arc::clone(&files);
        let token = Arc::clone(&token);
        let progress = Arc::clone(&progress);
        let counter = Arc::clone(&sent_counter);
        let deadline = cfg.deadline;
        let interrupt = cfg.interrupt_after_bytes;
        let corrupt = cfg.corrupt_chunk_once;
        let conn = conn.clone();
        handles.push(tokio::spawn(async move {
            let (send, recv) = conn
                .open_bi()
                .await
                .map_err(|e| Error::Protocol(format!("QUIC data stream: {e}")))?;
            let mut stream = BiStream { send, recv };
            transfer::sender_stream_on(
                &mut stream,
                stream_id,
                nstreams,
                &token,
                work,
                files,
                deadline,
                progress,
                counter,
                interrupt,
                corrupt,
            )
            .await
        }));
    }

    let mut sent_bytes = 0u64;
    for h in handles {
        sent_bytes += h
            .await
            .map_err(|e| Error::Other(format!("stream task panicked: {e}")))??;
    }

    transfer::sender_verify(&mut control, &cfg, files.as_slice(), &progress).await?;

    let report = SendReport {
        files: files
            .iter()
            .zip(mack.files.iter())
            .map(|(f, a)| transfer::SendFileResult {
                rel_path: f.rel_path.clone(),
                final_name: a.final_name.clone(),
            })
            .collect(),
        bytes_sent: sent_bytes,
    };

    // Closing explicitly makes the receiver's reads end cleanly rather than
    // waiting for an idle timeout.
    control.send.finish().ok();
    conn.close(0u32.into(), b"done");
    endpoint.wait_idle().await;

    Ok(report)
}

/// Duration to wait for a QUIC endpoint to shut down cleanly.
#[allow(dead_code)]
const SHUTDOWN_GRACE: Duration = Duration::from_millis(500);
