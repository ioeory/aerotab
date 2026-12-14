use std::io;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll};
use std::time::Duration;

use anyhow::Context as _;
use des::cipher::{BlockEncrypt, KeyInit};
use des::Des;
use sha2::{Digest as _, Sha256};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, ReadBuf};
use tokio::net::TcpStream;
use tokio::sync::mpsc;
use tokio_rustls::rustls::client::danger::{
    HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier,
};
use tokio_rustls::rustls::pki_types::{CertificateDer, ServerName, UnixTime};
use tokio_rustls::rustls::{
    ClientConfig, DigitallySignedStruct, Error as TlsError, RootCertStore, SignatureScheme,
};
use tokio_rustls::TlsConnector;
use vnc::{
    ClientKeyEvent, ClientMouseEvent, PixelFormat, Rect, VncConnector, VncEncoding, VncEvent,
    X11Event,
};
use zeroize::Zeroize;

use crate::protocol::{
    encode_clipboard_text, encode_cursor, encode_resize, encode_status_json, format_sha256_colon,
    ChannelStatus, ClientMessage, DirtyPipeline, DirtyRect, HelperBootstrap, SessionMetrics,
    StatusPayload, ACTION_CTRL_ALT_DEL, ACTION_VISIBLE_OFF, ACTION_VISIBLE_ON,
};

#[derive(Debug)]
struct NoCertVerifier {
    captured_sha256: Arc<Mutex<Option<String>>>,
}

impl ServerCertVerifier for NoCertVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _server_name: &ServerName<'_>,
        _ocsp_response: &[u8],
        _now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if let Ok(mut g) = self.captured_sha256.lock() {
            *g = Some(format_sha256_colon(&Sha256::digest(end_entity.as_ref())));
        }
        Ok(ServerCertVerified::assertion())
    }
    fn verify_tls12_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn verify_tls13_signature(
        &self,
        _: &[u8],
        _: &CertificateDer<'_>,
        _: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        Ok(HandshakeSignatureValid::assertion())
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        vec![
            SignatureScheme::RSA_PKCS1_SHA1,
            SignatureScheme::ECDSA_SHA1_Legacy,
            SignatureScheme::RSA_PKCS1_SHA256,
            SignatureScheme::ECDSA_NISTP256_SHA256,
            SignatureScheme::RSA_PKCS1_SHA384,
            SignatureScheme::ECDSA_NISTP384_SHA384,
            SignatureScheme::RSA_PKCS1_SHA512,
            SignatureScheme::ECDSA_NISTP521_SHA512,
            SignatureScheme::RSA_PSS_SHA256,
            SignatureScheme::RSA_PSS_SHA384,
            SignatureScheme::RSA_PSS_SHA512,
            SignatureScheme::ED25519,
        ]
    }
}

/// Captures server leaf certificate SHA-256 while still enforcing WebPKI root validation.
#[derive(Debug)]
struct CapturingStrictVerifier {
    inner: Arc<tokio_rustls::rustls::client::WebPkiServerVerifier>,
    captured_sha256: Arc<Mutex<Option<String>>>,
}

impl ServerCertVerifier for CapturingStrictVerifier {
    fn verify_server_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        intermediates: &[CertificateDer<'_>],
        server_name: &ServerName<'_>,
        ocsp_response: &[u8],
        now: UnixTime,
    ) -> Result<ServerCertVerified, TlsError> {
        if let Ok(mut g) = self.captured_sha256.lock() {
            *g = Some(format_sha256_colon(&Sha256::digest(end_entity.as_ref())));
        }
        self.inner
            .verify_server_cert(end_entity, intermediates, server_name, ocsp_response, now)
    }
    fn verify_tls12_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.inner.verify_tls12_signature(message, cert, dss)
    }
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> Result<HandshakeSignatureValid, TlsError> {
        self.inner.verify_tls13_signature(message, cert, dss)
    }
    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.inner.supported_verify_schemes()
    }
}

/// Streams a synthetic RFB 3.8 SecurityType::None handshake before handing off to an already
/// authenticated stream (used for VeNCrypt TLS) or replays peeked handshake bytes.
struct PreAuthRfbStream<S> {
    inner: S,
    read_prefix: Vec<u8>,
    read_pos: usize,
    skip_write: usize,
}

impl<S> PreAuthRfbStream<S> {
    fn from_authenticated_tls(inner: S) -> Self {
        // Server banner "RFB 003.008\n" (12) + [1 type, None=1] (2) + SecurityResult OK [0,0,0,0] (4)
        let mut read_prefix = b"RFB 003.008\n".to_vec();
        read_prefix.extend_from_slice(&[1, 1, 0, 0, 0, 0]);
        Self {
            inner,
            read_prefix,
            read_pos: 0,
            // Client writes "RFB 003.008\n" (12) + SecurityType::None [1] (1)
            skip_write: 13,
        }
    }

    fn replay_banner(inner: S, banner: [u8; 12], security_types: &[u8]) -> Self {
        let mut read_prefix = banner.to_vec();
        read_prefix.push(security_types.len() as u8);
        read_prefix.extend_from_slice(security_types);
        Self {
            inner,
            read_prefix,
            read_pos: 0,
            skip_write: 12,
        }
    }

    fn replay_raw_banner(inner: S, banner: [u8; 12]) -> Self {
        Self {
            inner,
            read_prefix: banner.to_vec(),
            read_pos: 0,
            skip_write: 0,
        }
    }
}

impl<S: AsyncRead + Unpin> AsyncRead for PreAuthRfbStream<S> {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        if self.read_pos < self.read_prefix.len() {
            let rem = &self.read_prefix[self.read_pos..];
            let n = rem.len().min(buf.remaining());
            buf.put_slice(&rem[..n]);
            self.read_pos += n;
            return Poll::Ready(Ok(()));
        }
        Pin::new(&mut self.inner).poll_read(cx, buf)
    }
}

impl<S: AsyncWrite + Unpin> AsyncWrite for PreAuthRfbStream<S> {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut TaskContext<'_>,
        buf: &[u8],
    ) -> Poll<io::Result<usize>> {
        if self.skip_write > 0 {
            let swallow = buf.len().min(self.skip_write);
            self.skip_write -= swallow;
            if swallow == buf.len() {
                return Poll::Ready(Ok(swallow));
            }
            match Pin::new(&mut self.inner).poll_write(cx, &buf[swallow..]) {
                Poll::Ready(Ok(n)) => return Poll::Ready(Ok(swallow + n)),
                other => return other,
            }
        }
        Pin::new(&mut self.inner).poll_write(cx, buf)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_flush(cx)
    }

    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.inner).poll_shutdown(cx)
    }
}

trait AsyncReadWrite: AsyncRead + AsyncWrite + Unpin + Send + Sync {}
impl<T: AsyncRead + AsyncWrite + Unpin + Send + Sync> AsyncReadWrite for T {}

fn vnc_des_response(challenge: &[u8; 16], password: &str) -> [u8; 16] {
    let mut key = [0u8; 8];
    for (dst, src) in key.iter_mut().zip(password.as_bytes().iter()) {
        *dst = src.reverse_bits();
    }
    let cipher = Des::new(&key.into());
    let mut out = [0u8; 16];
    out.copy_from_slice(challenge);
    let (b0, b1) = out.split_at_mut(8);
    cipher.encrypt_block(b0.into());
    cipher.encrypt_block(b1.into());
    key.zeroize();
    out
}

fn build_rustls_config(
    ignore_cert: bool,
    captured_sha256: Arc<Mutex<Option<String>>>,
) -> anyhow::Result<ClientConfig> {
    let verifier: Arc<dyn ServerCertVerifier> = if ignore_cert {
        Arc::new(NoCertVerifier { captured_sha256 })
    } else {
        let mut roots = RootCertStore::empty();
        for cert in rustls_native_certs::load_native_certs().certs {
            let _ = roots.add(cert);
        }
        let webpki = tokio_rustls::rustls::client::WebPkiServerVerifier::builder(Arc::new(roots))
            .build()
            .map_err(|e| anyhow::anyhow!("webpki verifier: {e}"))?;
        Arc::new(CapturingStrictVerifier {
            inner: webpki,
            captured_sha256,
        })
    };
    Ok(ClientConfig::builder()
        .dangerous()
        .with_custom_certificate_verifier(verifier)
        .with_no_client_auth())
}

async fn read_rfb_reason<S: AsyncRead + Unpin>(stream: &mut S) -> String {
    let Ok(len) = stream.read_u32().await else {
        return "authentication failed".into();
    };
    let len = usize::try_from(len).unwrap_or(0).min(1024);
    let mut buf = vec![0u8; len];
    if stream.read_exact(&mut buf).await.is_err() {
        return "authentication failed".into();
    }
    String::from_utf8_lossy(&buf).into_owned()
}

fn choose_vencrypt_subtype(subtypes: &[u32], has_password: bool) -> Option<u32> {
    // Only X.509 TLS subtypes (260..=262) work with rustls; 257..=259 are Anonymous DH (unsupported
    // by rustls and cause servers like TigerVNC to send fatal CloseNotify). 1/2 are plain RFB inside VeNCrypt.
    const ORDER_PW: &[u32] = &[261, 262, 260, 2, 1];
    const ORDER_NO_PW: &[u32] = &[260, 261, 262, 1, 2];
    let preferred = if has_password { ORDER_PW } else { ORDER_NO_PW };
    preferred.iter().copied().find(|c| subtypes.contains(c))
}

async fn negotiate_stream(
    mut tcp: TcpStream,
    host: &str,
    port: u16,
    username: &str,
    password: &str,
    ignore_cert: bool,
    out_tx: &mpsc::Sender<Vec<u8>>,
) -> anyhow::Result<(Box<dyn AsyncReadWrite>, Option<String>)> {
    let mut banner = [0u8; 12];
    tcp.read_exact(&mut banner)
        .await
        .context("read RFB banner")?;
    let is_38 = &banner >= b"RFB 003.008\n";
    if !is_38 {
        // Legacy RFB 3.3/3.7: replay only the banner to VncConnector without echoing back to server.
        return Ok((
            Box::new(PreAuthRfbStream::replay_raw_banner(tcp, banner)),
            None,
        ));
    }

    tcp.write_all(b"RFB 003.008\n").await?;
    let count = tcp.read_u8().await.context("read security type count")?;
    if count == 0 {
        let reason = read_rfb_reason(&mut tcp).await;
        anyhow::bail!("VNC server rejected handshake: {reason}");
    }
    let mut sec_types = vec![0u8; usize::from(count)];
    tcp.read_exact(&mut sec_types).await?;

    // Prefer VeNCrypt (19) when offered with X.509/plain subtypes; fall back to non-VeNCrypt security
    // types if the server only offers Anonymous DH TLS (257/258/259).
    if sec_types.contains(&19) {
        tcp.write_all(&[19]).await?;
        let srv_ver = [tcp.read_u8().await?, tcp.read_u8().await?];
        if srv_ver < [0, 2] {
            anyhow::bail!("unsupported VeNCrypt version {}.{}", srv_ver[0], srv_ver[1]);
        }
        tcp.write_all(&[0, 2]).await?;
        if tcp.read_u8().await? != 0 {
            anyhow::bail!("server rejected VeNCrypt 0.2");
        }
        let sub_count = tcp.read_u8().await?;
        let mut subtypes = Vec::with_capacity(usize::from(sub_count));
        for _ in 0..sub_count {
            subtypes.push(tcp.read_u32().await?);
        }
        let Some(chosen) = choose_vencrypt_subtype(&subtypes, !password.is_empty()) else {
            let fallback: Vec<u8> = sec_types.iter().copied().filter(|&t| t != 19).collect();
            if fallback.is_empty() {
                anyhow::bail!(
                    "VNC server only offered Anonymous TLS ({subtypes:?}) without X.509 certificate, which is unsupported; enable VncAuth or X509Vnc on the VNC server"
                );
            }
            drop(tcp);
            let mut tcp2 = TcpStream::connect((host, port))
                .await
                .with_context(|| format!("VNC reconnect without VeNCrypt {host}:{port}"))?;
            let _ = tcp2.set_nodelay(true);
            let mut banner2 = [0u8; 12];
            tcp2.read_exact(&mut banner2)
                .await
                .context("read RFB fallback banner")?;
            if &banner2 < b"RFB 003.008\n" {
                return Ok((
                    Box::new(PreAuthRfbStream::replay_raw_banner(tcp2, banner2)),
                    None,
                ));
            }
            tcp2.write_all(b"RFB 003.008\n").await?;
            let count2 = tcp2
                .read_u8()
                .await
                .context("read fallback security types")?;
            if count2 == 0 {
                let reason = read_rfb_reason(&mut tcp2).await;
                anyhow::bail!("VNC server rejected handshake: {reason}");
            }
            let mut sec2 = vec![0u8; usize::from(count2)];
            tcp2.read_exact(&mut sec2).await?;
            let filtered: Vec<u8> = sec2.into_iter().filter(|&t| t != 19).collect();
            if filtered.is_empty() {
                anyhow::bail!("no non-VeNCrypt fallback security types offered");
            }
            return Ok((
                Box::new(PreAuthRfbStream::replay_banner(tcp2, banner2, &filtered)),
                None,
            ));
        };
        tcp.write_all(&chosen.to_be_bytes()).await?;
        tcp.flush().await?;

        // Standard RFB subtypes inside VeNCrypt (1 = None, 2 = VncAuth) begin RFB auth immediately
        // with NO 0x01 acceptance byte; only TLS subtypes (260..=262) send the 0x01 ack byte.
        if matches!(chosen, 1 | 2) {
            let _ = out_tx
                .send(encode_status_json(&StatusPayload {
                    stage: "auth".into(),
                    message: None,
                    cert_sha256: None,
                    tls_verify_skipped: None,
                    channels: None,
                    metrics: None,
                }))
                .await;

            if chosen == 2 {
                let mut ch = [0u8; 16];
                tcp.read_exact(&mut ch).await?;
                let mut resp = vnc_des_response(&ch, password);
                tcp.write_all(&resp).await?;
                resp.zeroize();
                tcp.flush().await?;
            }
            if tcp.read_u32().await? != 0 {
                let reason = read_rfb_reason(&mut tcp).await;
                anyhow::bail!("VNC authentication failed: {reason}");
            }
            return Ok((
                Box::new(PreAuthRfbStream::from_authenticated_tls(tcp)),
                None,
            ));
        }

        if tcp.read_u8().await? != 1 {
            anyhow::bail!("server rejected VeNCrypt TLS subtype {chosen}");
        }

        let _ = out_tx
            .send(encode_status_json(&StatusPayload {
                stage: "tls_handshake".into(),
                message: None,
                cert_sha256: None,
                tls_verify_skipped: Some(ignore_cert),
                channels: None,
                metrics: None,
            }))
            .await;

        let captured_sha256 = Arc::new(Mutex::new(None));
        let cfg = build_rustls_config(ignore_cert, captured_sha256.clone())?;
        let server_name = ServerName::try_from(host.to_string())
            .or_else(|_| ServerName::try_from("localhost".to_string()))?;
        let mut tls = match TlsConnector::from(Arc::new(cfg))
            .connect(server_name, tcp)
            .await
        {
            Ok(s) => s,
            Err(e) => {
                let fp = captured_sha256.lock().ok().and_then(|g| g.clone());
                if fp.is_some() {
                    let _ = out_tx
                        .send(encode_status_json(&StatusPayload {
                            stage: "disconnected".into(),
                            message: Some(format!("VNC TLS certificate untrusted: {e}")),
                            cert_sha256: fp,
                            tls_verify_skipped: Some(false),
                            channels: None,
                            metrics: None,
                        }))
                        .await;
                }
                return Err(anyhow::anyhow!("VNC TLS handshake failed: {e}"));
            }
        };
        let fp = captured_sha256.lock().ok().and_then(|g| g.clone());

        let _ = out_tx
            .send(encode_status_json(&StatusPayload {
                stage: "auth".into(),
                message: None,
                cert_sha256: fp.clone(),
                tls_verify_skipped: Some(ignore_cert),
                channels: None,
                metrics: None,
            }))
            .await;

        match chosen {
            260 => {}
            261 => {
                let mut ch = [0u8; 16];
                tls.read_exact(&mut ch).await?;
                let mut resp = vnc_des_response(&ch, password);
                tls.write_all(&resp).await?;
                resp.zeroize();
            }
            262 => {
                let u = username.as_bytes();
                let p = password.as_bytes();
                tls.write_all(&u32::try_from(u.len())?.to_be_bytes())
                    .await?;
                tls.write_all(&u32::try_from(p.len())?.to_be_bytes())
                    .await?;
                tls.write_all(u).await?;
                tls.write_all(p).await?;
            }
            _ => unreachable!(),
        }
        tls.flush().await?;
        if tls.read_u32().await? != 0 {
            let reason = read_rfb_reason(&mut tls).await;
            anyhow::bail!("VNC authentication failed: {reason}");
        }
        return Ok((Box::new(PreAuthRfbStream::from_authenticated_tls(tls)), fp));
    }

    Ok((
        Box::new(PreAuthRfbStream::replay_banner(tcp, banner, &sec_types)),
        None,
    ))
}

fn blit_rect(fb: &mut [u8], fb_w: u16, fb_h: u16, rect: Rect, src: &[u8]) {
    let row_bytes = usize::from(rect.width) * 4;
    let fb_stride = usize::from(fb_w) * 4;
    for row in 0..usize::from(rect.height) {
        let dy = usize::from(rect.y) + row;
        if dy >= usize::from(fb_h) {
            break;
        }
        let copy_cols =
            usize::from(rect.width).min(usize::from(fb_w).saturating_sub(usize::from(rect.x)));
        let copy_bytes = copy_cols * 4;
        let src_off = row * row_bytes;
        let dst_off = dy * fb_stride + usize::from(rect.x) * 4;
        if src_off + copy_bytes <= src.len() && dst_off + copy_bytes <= fb.len() {
            fb[dst_off..dst_off + copy_bytes].copy_from_slice(&src[src_off..src_off + copy_bytes]);
        }
    }
}

fn copy_rect_in_fb(fb: &mut [u8], fb_w: u16, fb_h: u16, dst: Rect, src: Rect) {
    let w = usize::from(dst.width.min(src.width));
    let h = usize::from(dst.height.min(src.height));
    if w == 0
        || h == 0
        || usize::from(dst.x) + w > usize::from(fb_w)
        || usize::from(dst.y) + h > usize::from(fb_h)
        || usize::from(src.x) + w > usize::from(fb_w)
        || usize::from(src.y) + h > usize::from(fb_h)
    {
        return;
    }
    let fb_stride = usize::from(fb_w) * 4;
    let mut tmp = vec![0u8; w * h * 4];
    for row in 0..h {
        let s = (usize::from(src.y) + row) * fb_stride + usize::from(src.x) * 4;
        tmp[row * w * 4..(row + 1) * w * 4].copy_from_slice(&fb[s..s + w * 4]);
    }
    for row in 0..h {
        let d = (usize::from(dst.y) + row) * fb_stride + usize::from(dst.x) * 4;
        fb[d..d + w * 4].copy_from_slice(&tmp[row * w * 4..(row + 1) * w * 4]);
    }
}

pub async fn run(
    mut bootstrap: HelperBootstrap,
    out_tx: mpsc::Sender<Vec<u8>>,
    mut in_rx: mpsc::Receiver<ClientMessage>,
) -> anyhow::Result<()> {
    let _ = out_tx
        .send(encode_status_json(&StatusPayload {
            stage: "tcp_connect".into(),
            message: None,
            cert_sha256: None,
            tls_verify_skipped: None,
            channels: None,
            metrics: None,
        }))
        .await;

    let tcp = TcpStream::connect((bootstrap.host.as_str(), bootstrap.port))
        .await
        .with_context(|| format!("VNC TCP connect {}:{}", bootstrap.host, bootstrap.port))?;
    let _ = tcp.set_nodelay(true);

    let password = std::mem::take(&mut bootstrap.password);
    let (stream, cert_sha256) = negotiate_stream(
        tcp,
        &bootstrap.host,
        bootstrap.port,
        &bootstrap.username,
        &password,
        bootstrap.ignore_cert,
        &out_tx,
    )
    .await?;

    let pw_clone = password.clone();
    let connector = VncConnector::new(stream)
        .set_auth_method(async move { Ok(pw_clone) })
        .add_encoding(VncEncoding::Tight)
        .add_encoding(VncEncoding::Zrle)
        .add_encoding(VncEncoding::CopyRect)
        .add_encoding(VncEncoding::Raw)
        .add_encoding(VncEncoding::DesktopSizePseudo)
        .add_encoding(VncEncoding::ExtendedDesktopSizePseudo)
        .add_encoding(VncEncoding::CursorPseudo)
        .allow_shared(true)
        .set_pixel_format(PixelFormat::rgba());

    drop(password);
    bootstrap.zeroize_secrets();

    let client = connector
        .build()
        .map_err(|e| anyhow::anyhow!("VNC build: {e}"))?
        .try_start()
        .await
        .map_err(|e| anyhow::anyhow!("VNC connect: {e}"))?
        .finish()
        .map_err(|e| anyhow::anyhow!("VNC finish: {e}"))?;

    let _ = out_tx
        .send(encode_status_json(&StatusPayload {
            stage: "ready".into(),
            message: None,
            cert_sha256,
            tls_verify_skipped: Some(bootstrap.ignore_cert),
            channels: Some(ChannelStatus {
                cliprdr: Some("rfb-cut-text".into()),
                disp: Some("extended-desktop-size".into()),
                rdpsnd: Some("unsupported-by-vnc".into()),
                rdpdr: Some("unsupported-by-vnc".into()),
                egfx: Some("tight/zrle".into()),
            }),
            metrics: None,
        }))
        .await;

    let mut fb_w: u16 = bootstrap.width.max(1);
    let mut fb_h: u16 = bootstrap.height.max(1);
    let mut fb = vec![0u8; usize::from(fb_w) * usize::from(fb_h) * 4];
    let mut pipeline = DirtyPipeline::default();
    let mut frames_in_window: u32 = 0;

    let _ = client.input(X11Event::FullRefresh).await;
    let mut refresh_tick = tokio::time::interval(Duration::from_millis(33));
    refresh_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut telemetry_tick = tokio::time::interval(Duration::from_secs(2));
    telemetry_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        tokio::select! {
            _ = refresh_tick.tick() => {
                let _ = client.input(X11Event::Refresh).await;
            }
            _ = telemetry_tick.tick() => {
                let fps = frames_in_window / 2;
                frames_in_window = 0;
                let _ = out_tx.send(encode_status_json(&StatusPayload {
                    stage: "ready".into(),
                    message: None,
                    cert_sha256: None,
                    tls_verify_skipped: None,
                    channels: None,
                    metrics: Some(SessionMetrics {
                        rtt_ms: None,
                        fps: Some(fps),
                        dropped_frames: Some(pipeline.dropped_frames),
                    }),
                })).await;
            }
            msg = in_rx.recv() => {
                let Some(msg) = msg else { break };
                match msg {
                    ClientMessage::FrameAck { frame_id } => pipeline.on_frame_ack(frame_id),
                    ClientMessage::KeyEvent { down, code, unicode_cp, flags } => {
                        let keysym = if (flags & crate::protocol::KEY_FLAG_UNICODE) != 0 && unicode_cp >= 0x20 {
                            if unicode_cp < 0x100 { unicode_cp } else { 0x0100_0000 | unicode_cp }
                        } else {
                            code
                        };
                        if keysym != 0 {
                            let _ = client.input(X11Event::KeyEvent(ClientKeyEvent { keycode: keysym, down })).await;
                        }
                    }
                    ClientMessage::PointerEvent { x, y, buttons, wheel_y, .. } => {
                        let mut mask = buttons & 0x07;
                        if wheel_y > 0 {
                            mask |= 0x08;
                        } else if wheel_y < 0 {
                            mask |= 0x10;
                        }
                        let _ = client.input(X11Event::PointerEvent(ClientMouseEvent {
                            position_x: x,
                            position_y: y,
                            bottons: mask,
                        })).await;
                        if (mask & 0x18) != 0 {
                            let _ = client.input(X11Event::PointerEvent(ClientMouseEvent {
                                position_x: x,
                                position_y: y,
                                bottons: buttons & 0x07,
                            })).await;
                        }
                    }
                    ClientMessage::RequestResize { width, height } => {
                        let w = width.clamp(200, 8192);
                        let h = height.clamp(200, 8192);
                        let _ = client.resize_desktop(w, h).await;
                    }
                    ClientMessage::ClipboardText(text) => {
                        let _ = client.input(X11Event::CopyText(text)).await;
                    }
                    ClientMessage::Action(act) => match act {
                        ACTION_CTRL_ALT_DEL => {
                            for (ks, down) in [
                                (0xFFE3u32, true),
                                (0xFFE9u32, true),
                                (0xFFFFu32, true),
                                (0xFFFFu32, false),
                                (0xFFE9u32, false),
                                (0xFFE3u32, false),
                            ] {
                                let _ = client.input(X11Event::KeyEvent(ClientKeyEvent { keycode: ks, down })).await;
                            }
                        }
                        ACTION_VISIBLE_OFF => pipeline.set_visible(false),
                        ACTION_VISIBLE_ON => {
                            pipeline.set_visible(true);
                            pipeline.mark_dirty(DirtyRect { x: 0, y: 0, w: fb_w, h: fb_h }, fb_w, fb_h);
                            let _ = client.input(X11Event::FullRefresh).await;
                        }
                        _ => {}
                    }
                }
            }
            ev = client.recv_event() => {
                let ev = ev.map_err(|e| anyhow::anyhow!("VNC event error: {e}"))?;
                match ev {
                    VncEvent::SetResolution(screen) => {
                        let nw = screen.width.max(1);
                        let nh = screen.height.max(1);
                        if nw != fb_w || nh != fb_h {
                            fb_w = nw;
                            fb_h = nh;
                            fb = vec![0u8; usize::from(fb_w) * usize::from(fb_h) * 4];
                            let _ = out_tx.send(encode_resize(fb_w, fb_h)).await;
                        }
                    }
                    VncEvent::DesktopUpdate(update) => {
                        if let Some(layout) = update.layout {
                            let nw = layout.width.max(1);
                            let nh = layout.height.max(1);
                            if nw != fb_w || nh != fb_h {
                                fb_w = nw;
                                fb_h = nh;
                                fb = vec![0u8; usize::from(fb_w) * usize::from(fb_h) * 4];
                                let _ = out_tx.send(encode_resize(fb_w, fb_h)).await;
                            }
                        }
                    }
                    VncEvent::RawImage(rect, data) => {
                        blit_rect(&mut fb, fb_w, fb_h, rect, &data);
                        pipeline.mark_dirty(DirtyRect { x: rect.x, y: rect.y, w: rect.width, h: rect.height }, fb_w, fb_h);
                        frames_in_window = frames_in_window.saturating_add(1);
                    }
                    VncEvent::Copy(dst, src) => {
                        copy_rect_in_fb(&mut fb, fb_w, fb_h, dst, src);
                        pipeline.mark_dirty(DirtyRect { x: dst.x, y: dst.y, w: dst.width, h: dst.height }, fb_w, fb_h);
                        frames_in_window = frames_in_window.saturating_add(1);
                    }
                    VncEvent::SetCursor(rect, data) => {
                        if rect.width == 0 || rect.height == 0 {
                            let _ = out_tx.send(encode_cursor(0, 0, 0, 0, 0, &[])).await;
                        } else {
                            let _ = out_tx.send(encode_cursor(2, rect.x, rect.y, rect.width, rect.height, &data)).await;
                        }
                    }
                    VncEvent::Text(text) => {
                        let _ = out_tx.send(encode_clipboard_text(&text)).await;
                    }
                    VncEvent::Error(err) => {
                        anyhow::bail!("VNC server error: {err}");
                    }
                    _ => {}
                }
            }
        }

        if pipeline.can_emit() {
            for frame in pipeline.drain_frames(&fb, fb_w, fb_h) {
                if out_tx.send(frame).await.is_err() {
                    return Ok(());
                }
            }
        }
    }

    let _ = client.close().await;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn choose_vencrypt_subtype_skips_anonymous_dh_and_prefers_x509() {
        assert_eq!(choose_vencrypt_subtype(&[257, 258, 259], true), None);
        assert_eq!(choose_vencrypt_subtype(&[258, 261], true), Some(261));
        assert_eq!(choose_vencrypt_subtype(&[258, 260, 261], false), Some(260));
        assert_eq!(choose_vencrypt_subtype(&[258, 2, 1], true), Some(2));
        assert_eq!(choose_vencrypt_subtype(&[257, 1, 2], false), Some(1));
    }

    #[tokio::test]
    async fn negotiate_stream_handles_vencrypt_plain_vncauth_without_tls_ack_byte() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();

        let server = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            sock.write_all(b"RFB 003.008\n").await.unwrap();
            let mut banner = [0u8; 12];
            sock.read_exact(&mut banner).await.unwrap();
            assert_eq!(&banner, b"RFB 003.008\n");
            // Offer VeNCrypt (19) only.
            sock.write_all(&[1, 19]).await.unwrap();
            assert_eq!(sock.read_u8().await.unwrap(), 19);
            // VeNCrypt server version 0.2, accept client 0.2 -> 0.
            sock.write_all(&[0, 2]).await.unwrap();
            let mut ver = [0u8; 2];
            sock.read_exact(&mut ver).await.unwrap();
            assert_eq!(ver, [0, 2]);
            sock.write_all(&[0]).await.unwrap();
            // Offer 2 subtypes: 258 (TLSVnc) and 2 (Plain VncAuth).
            sock.write_all(&[2]).await.unwrap();
            sock.write_all(&258u32.to_be_bytes()).await.unwrap();
            sock.write_all(&2u32.to_be_bytes()).await.unwrap();
            // Client must pick 2, and TigerVNC immediately sends 16-byte challenge (NO 0x01 ack).
            assert_eq!(sock.read_u32().await.unwrap(), 2);
            let challenge = [0x42u8; 16];
            sock.write_all(&challenge).await.unwrap();
            let mut client_resp = [0u8; 16];
            sock.read_exact(&mut client_resp).await.unwrap();
            assert_eq!(client_resp, vnc_des_response(&challenge, "secretpw"));
            // SecurityResult = OK (0)
            sock.write_all(&0u32.to_be_bytes()).await.unwrap();
            // Post-auth payload: read 1-byte ClientInit and echo 0x7f.
            assert_eq!(sock.read_u8().await.unwrap(), 1);
            sock.write_all(&[0x7f]).await.unwrap();
        });

        let tcp = TcpStream::connect(addr).await.unwrap();
        let (out_tx, _out_rx) = mpsc::channel(8);
        let (mut stream, cert) = negotiate_stream(
            tcp,
            "127.0.0.1",
            addr.port(),
            "",
            "secretpw",
            false,
            &out_tx,
        )
        .await
        .unwrap();
        assert!(cert.is_none());

        // Simulate VncConnector consuming synthetic banner + SecurityResult=0 and sending ClientInit=1.
        let mut prefix = [0u8; 18];
        stream.read_exact(&mut prefix).await.unwrap();
        assert_eq!(&prefix[..12], b"RFB 003.008\n");
        stream.write_all(b"RFB 003.008\n").await.unwrap();
        stream.write_all(&[1]).await.unwrap();
        stream.write_all(&[1]).await.unwrap(); // ClientInit
        stream.flush().await.unwrap();
        assert_eq!(stream.read_u8().await.unwrap(), 0x7f);
        server.await.unwrap();
    }
}
