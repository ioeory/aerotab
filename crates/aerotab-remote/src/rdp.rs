use std::borrow::Cow;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::Context as _;
use ironrdp_cliprdr::backend::CliprdrBackend;
use ironrdp_cliprdr::pdu::{
    ClipboardFormat, ClipboardFormatId, ClipboardGeneralCapabilityFlags, FileContentsRequest,
    FileContentsResponse, FormatDataRequest, FormatDataResponse, LockDataId,
    OwnedFormatDataResponse,
};
use ironrdp_cliprdr::CliprdrClient;
use ironrdp_connector::connection_activation::{
    ConnectionActivationSequence, ConnectionActivationState,
};
use ironrdp_connector::{
    ClientConnector, Config as ConnectorConfig, Credentials, DesktopSize, ServerName,
};
use ironrdp_core::WriteBuf;
use ironrdp_displaycontrol::client::DisplayControlClient;
use ironrdp_displaycontrol::pdu::MonitorLayoutEntry;
use ironrdp_dvc::DrdynvcClient;
use ironrdp_egfx::client::{GraphicsPipelineClient, GraphicsPipelineHandler};
use ironrdp_graphics::image_processing::PixelFormat;
use ironrdp_pdu::gcc::{ConnectionType, KeyboardType};
use ironrdp_pdu::input::fast_path::{FastPathInputEvent, KeyboardFlags};
use ironrdp_pdu::input::mouse::PointerFlags;
use ironrdp_pdu::input::{MousePdu, MouseXPdu};
use ironrdp_pdu::rdp::capability_sets::{MajorPlatformType, RailSupportLevel};
use ironrdp_pdu::rdp::client_info::{CompressionType, PerformanceFlags, TimezoneInfo};
#[cfg(feature = "drives")]
use ironrdp_rdpdr::backend::RdpdrBackendFactory as _;
use ironrdp_rdpdr::Rdpdr;
use ironrdp_rdpsnd::client::{NoopRdpsndBackend, Rdpsnd, RdpsndClientHandler};
use ironrdp_rdpsnd::pdu::{AudioFormat, PitchPdu, VolumePdu};
use ironrdp_session::image::DecodedImage;
use ironrdp_session::{encode_fastpath_input, ActiveStageBuilder, ActiveStageOutput};
use ironrdp_svc::StaticChannelSet;
use ironrdp_tls::{CertificateValidation, CertificateValidationCallback};
use ironrdp_tokio::{NetworkClient, TokioFramed};
use sha2::{Digest as _, Sha256};
use tokio::net::TcpStream;
use tokio::sync::mpsc;

use crate::protocol::{
    encode_clipboard_text, encode_cursor, encode_resize, encode_status_json, format_sha256_colon,
    ChannelStatus, ClientMessage, DirtyPipeline, DirtyRect, DriveShare, HelperBootstrap,
    SessionMetrics, StatusPayload, ACTION_AUDIO_MUTE_OFF, ACTION_AUDIO_MUTE_ON,
    ACTION_CTRL_ALT_DEL, ACTION_VISIBLE_OFF, ACTION_VISIBLE_ON, KEY_FLAG_EXTENDED,
    KEY_FLAG_UNICODE,
};

struct NoopNetworkClient;

impl NetworkClient for NoopNetworkClient {
    async fn send(
        &mut self,
        _network_request: &ironrdp_connector::sspi::generator::NetworkRequest,
    ) -> ironrdp_connector::ConnectorResult<Vec<u8>> {
        Err(ironrdp_connector::reason_err!(
            "CredSSP",
            "external Kerberos KDC proxy HTTP requests are not configured"
        ))
    }
}

struct NoopGfxHandler;

impl GraphicsPipelineHandler for NoopGfxHandler {}

#[derive(Debug)]
struct MuteableRdpsndBackend {
    muted: Arc<AtomicBool>,
    #[cfg(feature = "audio")]
    inner: Option<ironrdp_rdpsnd_native::cpal::RdpsndBackend>,
    noop: NoopRdpsndBackend,
}

impl MuteableRdpsndBackend {
    fn new(enabled: bool, muted: Arc<AtomicBool>, status_out: &mut Option<String>) -> Self {
        if !enabled {
            *status_out = Some("disabled".into());
            return Self {
                muted,
                #[cfg(feature = "audio")]
                inner: None,
                noop: NoopRdpsndBackend,
            };
        }
        #[cfg(feature = "audio")]
        {
            let backend = ironrdp_rdpsnd_native::cpal::RdpsndBackend::with_config(
                ironrdp_rdpsnd_native::cpal::PlaybackConfig::default(),
            );
            *status_out = Some("native-os".into());
            Self {
                muted,
                inner: Some(backend),
                noop: NoopRdpsndBackend,
            }
        }
        #[cfg(not(feature = "audio"))]
        {
            *status_out = Some("unavailable-headless".into());
            Self {
                muted,
                noop: NoopRdpsndBackend,
            }
        }
    }
}

impl RdpsndClientHandler for MuteableRdpsndBackend {
    fn get_flags(&self) -> ironrdp_rdpsnd::pdu::AudioFormatFlags {
        #[cfg(feature = "audio")]
        if let Some(inner) = &self.inner {
            return inner.get_flags();
        }
        self.noop.get_flags()
    }

    fn get_formats(&self) -> &[AudioFormat] {
        #[cfg(feature = "audio")]
        if let Some(inner) = &self.inner {
            return inner.get_formats();
        }
        self.noop.get_formats()
    }

    fn choose_formats(&self, server_formats: &[AudioFormat]) -> Vec<AudioFormat> {
        #[cfg(feature = "audio")]
        if let Some(inner) = &self.inner {
            return inner.choose_formats(server_formats);
        }
        self.noop.choose_formats(server_formats)
    }

    fn wave(&mut self, _format: &AudioFormat, _ts: u32, _data: Cow<'_, [u8]>) {
        if !self.muted.load(Ordering::Relaxed) {
            #[cfg(feature = "audio")]
            if let Some(inner) = &mut self.inner {
                inner.wave(_format, _ts, _data);
            }
        }
    }

    fn playback_latency(&self) -> Duration {
        #[cfg(feature = "audio")]
        if let Some(inner) = &self.inner {
            return inner.playback_latency();
        }
        Duration::ZERO
    }

    fn set_volume(&mut self, _volume: VolumePdu) {
        #[cfg(feature = "audio")]
        if let Some(inner) = &mut self.inner {
            inner.set_volume(_volume);
        }
    }

    fn set_pitch(&mut self, _pitch: PitchPdu) {
        #[cfg(feature = "audio")]
        if let Some(inner) = &mut self.inner {
            inner.set_pitch(_pitch);
        }
    }

    fn close(&mut self) {
        #[cfg(feature = "audio")]
        if let Some(inner) = &mut self.inner {
            inner.close();
        }
    }
}

#[derive(Debug)]
enum ClipEvent {
    RemoteText(String),
    FormatDataRequest(FormatDataRequest),
    RequestInitialCopy,
}

#[derive(Debug)]
struct TextClipboardBackend {
    tx: mpsc::UnboundedSender<ClipEvent>,
    pending_remote_unicode: bool,
}

impl ironrdp_core::AsAny for TextClipboardBackend {
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn core::any::Any {
        self
    }
}

impl CliprdrBackend for TextClipboardBackend {
    fn temporary_directory(&self) -> &str {
        ""
    }

    fn client_capabilities(&self) -> ClipboardGeneralCapabilityFlags {
        ClipboardGeneralCapabilityFlags::USE_LONG_FORMAT_NAMES
    }

    fn on_ready(&mut self) {}

    fn on_request_format_list(&mut self) {
        let _ = self.tx.send(ClipEvent::RequestInitialCopy);
    }

    fn on_process_negotiated_capabilities(
        &mut self,
        _capabilities: ClipboardGeneralCapabilityFlags,
    ) {
    }

    fn on_remote_copy(&mut self, available_formats: &[ClipboardFormat]) {
        let has_unicode = available_formats
            .iter()
            .any(|f| f.id == ClipboardFormatId::CF_UNICODETEXT);
        self.pending_remote_unicode = has_unicode;
        if has_unicode {
            let _ = self.tx.send(ClipEvent::RemoteText(String::new()));
        }
    }

    fn on_format_data_request(&mut self, request: FormatDataRequest) {
        let _ = self.tx.send(ClipEvent::FormatDataRequest(request));
    }

    fn on_format_data_response(&mut self, response: FormatDataResponse<'_>) {
        if response.is_error() {
            return;
        }
        let data = response.data();
        if data.len() < 2 {
            return;
        }
        let mut units = Vec::with_capacity(data.len() / 2);
        for chunk in data.chunks_exact(2) {
            let u = u16::from_le_bytes([chunk[0], chunk[1]]);
            if u == 0 {
                break;
            }
            units.push(u);
        }
        let text = String::from_utf16_lossy(&units);
        if !text.is_empty() {
            let _ = self.tx.send(ClipEvent::RemoteText(format!("\x01{text}")));
        }
    }

    fn on_file_contents_request(&mut self, _request: FileContentsRequest) {}
    fn on_file_contents_response(&mut self, _response: FileContentsResponse<'_>) {}
    fn on_lock(&mut self, _data_id: LockDataId) {}
    fn on_unlock(&mut self, _data_id: LockDataId) {}
    fn now_ms(&self) -> u64 {
        0
    }
    fn elapsed_ms(&self, _since_ms: u64) -> u64 {
        0
    }
}

#[cfg(all(feature = "drives", any(target_os = "macos", target_os = "linux")))]
#[derive(Debug)]
struct ReadOnlyGuardBackend {
    inner: Box<dyn ironrdp_rdpdr::backend::RdpdrBackend>,
}

#[cfg(all(feature = "drives", any(target_os = "macos", target_os = "linux")))]
impl ironrdp_core::AsAny for ReadOnlyGuardBackend {
    fn as_any(&self) -> &dyn core::any::Any {
        self
    }
    fn as_any_mut(&mut self) -> &mut dyn core::any::Any {
        self
    }
}

#[cfg(all(feature = "drives", any(target_os = "macos", target_os = "linux")))]
impl ironrdp_rdpdr::backend::RdpdrBackend for ReadOnlyGuardBackend {
    fn reset(&mut self) -> ironrdp_pdu::PduResult<()> {
        self.inner.reset()
    }
    fn restore_drive(&mut self, device_id: u32) -> ironrdp_pdu::PduResult<()> {
        self.inner.restore_drive(device_id)
    }
    fn handle_server_device_announce_response(
        &mut self,
        pdu: ironrdp_rdpdr::pdu::efs::ServerDeviceAnnounceResponse,
    ) -> ironrdp_pdu::PduResult<()> {
        self.inner.handle_server_device_announce_response(pdu)
    }
    fn handle_scard_call(
        &mut self,
        req: ironrdp_rdpdr::pdu::efs::DeviceControlRequest<ironrdp_rdpdr::pdu::esc::ScardIoCtlCode>,
        call: ironrdp_rdpdr::pdu::esc::ScardCall,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_svc::SvcMessage>> {
        self.inner.handle_scard_call(req, call)
    }
    fn handle_drive_io_request(
        &mut self,
        req: ironrdp_rdpdr::pdu::efs::ServerDriveIoRequest,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_svc::SvcMessage>> {
        use ironrdp_rdpdr::pdu::efs::{
            ClientDriveSetInformationResponse, DeviceIoResponse, DeviceWriteResponse, NtStatus,
            ServerDriveIoRequest,
        };
        use ironrdp_rdpdr::pdu::RdpdrPdu;
        use ironrdp_svc::SvcMessage;
        match &req {
            ServerDriveIoRequest::DeviceWriteRequest(w) => Ok(vec![SvcMessage::from(
                RdpdrPdu::DeviceWriteResponse(DeviceWriteResponse {
                    device_io_reply: DeviceIoResponse::new(
                        w.device_io_request.clone(),
                        NtStatus::ACCESS_DENIED,
                    ),
                    length: 0,
                }),
            )]),
            ServerDriveIoRequest::ServerDriveSetInformationRequest(s) => {
                let rsp = ClientDriveSetInformationResponse::new(s, NtStatus::ACCESS_DENIED)
                    .map_err(|e| ironrdp_pdu::pdu_other_err!("encode set info rsp", source: e))?;
                Ok(vec![SvcMessage::from(
                    RdpdrPdu::ClientDriveSetInformationResponse(rsp),
                )])
            }
            _ => self.inner.handle_drive_io_request(req),
        }
    }
    fn handle_printer_io_request(
        &mut self,
        req: ironrdp_rdpdr::pdu::efs::PrinterIoRequest,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_svc::SvcMessage>> {
        self.inner.handle_printer_io_request(req)
    }
    fn handle_port_io_request(
        &mut self,
        req: ironrdp_rdpdr::pdu::esp::PortIoRequest,
    ) -> ironrdp_pdu::PduResult<Vec<ironrdp_svc::SvcMessage>> {
        self.inner.handle_port_io_request(req)
    }
}

#[cfg(not(feature = "drives"))]
fn build_rdpdr_channel(
    _drives: &[DriveShare],
    _computer_name: &str,
) -> (Option<Rdpdr>, Option<String>) {
    (None, None)
}

#[cfg(feature = "drives")]
fn build_rdpdr_channel(
    drives: &[DriveShare],
    computer_name: &str,
) -> (Option<Rdpdr>, Option<String>) {
    if drives.is_empty() {
        return (None, None);
    }

    #[cfg(windows)]
    {
        use ironrdp_rdpdr_native::{RedirectedDrive, WindowsRdpdrBackendFactory};
        let mut built = Vec::new();
        let mut skipped = 0usize;
        for (idx, d) in drives.iter().enumerate() {
            let dev_id = u32::try_from(idx + 1).unwrap_or(1);
            match RedirectedDrive::new(dev_id, d.name.clone(), &d.path, d.read_only) {
                Ok(rd) => built.push(rd),
                Err(_) => skipped += 1,
            }
        }
        if built.is_empty() {
            return (None, Some("no valid local drive paths".into()));
        }
        let product_res = WindowsRdpdrBackendFactory::from_drives(built)
            .map_err(|e| e.to_string())
            .and_then(|f| f.build_rdpdr_backend().map_err(|e| e.to_string()));
        match product_res {
            Ok(product) => {
                let (backend, announced) = product.into_parts();
                let count = announced.len();
                let list = announced.into_iter().map(|d| d.into_parts()).collect();
                let status = if skipped > 0 {
                    format!("mounted:{count} (skipped:{skipped})")
                } else {
                    format!("mounted:{count}")
                };
                (
                    Some(Rdpdr::new(backend, computer_name.to_string()).with_drives(Some(list))),
                    Some(status),
                )
            }
            Err(e) => (None, Some(format!("rdpdr error: {e}"))),
        }
    }

    #[cfg(any(target_os = "macos", target_os = "linux"))]
    {
        use ironrdp_rdpdr_native::backend::NixRdpdrBackendFactory;
        let first = drives
            .iter()
            .find(|d| std::path::Path::new(&d.path).is_dir());
        let Some(drive) = first else {
            return (None, Some("no existing local directory".into()));
        };
        let factory =
            NixRdpdrBackendFactory::new(drive.path.clone()).with_drive(1, drive.name.clone());
        match factory.build_rdpdr_backend() {
            Ok(product) => {
                let (backend, announced) = product.into_parts();
                let backend: Box<dyn ironrdp_rdpdr::backend::RdpdrBackend> = if drive.read_only {
                    Box::new(ReadOnlyGuardBackend { inner: backend })
                } else {
                    backend
                };
                let list = announced.into_iter().map(|d| d.into_parts()).collect();
                let extra = drives.len().saturating_sub(1);
                let status = if extra > 0 {
                    format!("mounted:1 (unix supports 1 root; skipped:{extra})")
                } else {
                    "mounted:1".into()
                };
                (
                    Some(Rdpdr::new(backend, computer_name.to_string()).with_drives(Some(list))),
                    Some(status),
                )
            }
            Err(e) => (None, Some(format!("rdpdr error: {e}"))),
        }
    }

    #[cfg(not(any(windows, target_os = "macos", target_os = "linux")))]
    {
        let _ = computer_name;
        (None, Some("unsupported platform".into()))
    }
}

async fn emit_status(
    out_tx: &mpsc::Sender<Vec<u8>>,
    stage: &str,
    message: Option<String>,
    cert_sha256: Option<String>,
    tls_verify_skipped: Option<bool>,
    channels: Option<ChannelStatus>,
    metrics: Option<SessionMetrics>,
) {
    let _ = out_tx
        .send(encode_status_json(&StatusPayload {
            stage: stage.to_string(),
            message,
            cert_sha256,
            tls_verify_skipped,
            channels,
            metrics,
        }))
        .await;
}

pub async fn run(
    mut bootstrap: HelperBootstrap,
    out_tx: mpsc::Sender<Vec<u8>>,
    mut in_rx: mpsc::Receiver<ClientMessage>,
) -> anyhow::Result<()> {
    let width = bootstrap.width.clamp(200, 8192) & !1;
    let height = bootstrap.height.clamp(200, 8192);
    let computer_name = if bootstrap.computer_name.trim().is_empty() {
        "AeroTab".to_string()
    } else {
        bootstrap.computer_name.chars().take(15).collect()
    };

    emit_status(&out_tx, "tcp_connect", None, None, None, None, None).await;
    let tcp = TcpStream::connect((bootstrap.host.as_str(), bootstrap.port))
        .await
        .with_context(|| format!("TCP connect {}:{}", bootstrap.host, bootstrap.port))?;
    let _ = tcp.set_nodelay(true);
    let client_addr = tcp.local_addr().context("local_addr")?;

    let mut config = ConnectorConfig {
        credentials: Credentials::UsernamePassword {
            username: bootstrap.username.clone(),
            password: bootstrap.password.clone(),
        },
        domain: if bootstrap.domain.trim().is_empty() {
            None
        } else {
            Some(bootstrap.domain.clone())
        },
        // Enable both TLS and CredSSP so Windows NLA and xrdp both negotiate cleanly.
        enable_tls: true,
        enable_credssp: true,
        enable_standard_rdp_security: false,
        keyboard_type: KeyboardType::IBM_ENHANCED,
        keyboard_subtype: 0,
        keyboard_layout: 0x0409,
        keyboard_functional_keys_count: 12,
        ime_file_name: String::new(),
        dig_product_id: String::new(),
        desktop_size: DesktopSize { width, height },
        monitor_layout: None,
        desktop_scale_factor: 0,
        desktop_physical_size: None,
        desktop_orientation: None,
        device_scale_factor: None,
        monitor_extended_layout: None,
        relative_mouse_input: false,
        bitmap: None,
        client_build: 0,
        client_name: computer_name.clone(),
        client_dir: "C:\\Windows\\System32\\mstscax.dll".to_string(),
        alternate_shell: String::new(),
        work_dir: String::new(),
        remote_application_mode: false,
        rail_support_level: RailSupportLevel::empty(),
        #[cfg(windows)]
        platform: MajorPlatformType::WINDOWS,
        #[cfg(target_os = "macos")]
        platform: MajorPlatformType::MACINTOSH,
        #[cfg(not(any(windows, target_os = "macos")))]
        platform: MajorPlatformType::UNIX,
        hardware_id: None,
        connection_type: ConnectionType::Lan,
        request_data: None,
        autologon: false,
        enable_audio_playback: bootstrap.rdp_audio,
        enable_audio_capture: false,
        compression_type: Some(CompressionType::Rdp61),
        enable_server_pointer: true,
        pointer_software_rendering: false,
        multitransport_flags: None,
        performance_flags: PerformanceFlags::default(),
        license_cache: None,
        timezone_info: TimezoneInfo::default(),
        support_dyn_vc_gfx_protocol: true,
    };

    bootstrap.zeroize_secrets();

    let (clip_tx, mut clip_rx) = mpsc::unbounded_channel::<ClipEvent>();
    let cliprdr = CliprdrClient::new(Box::new(TextClipboardBackend {
        tx: clip_tx,
        pending_remote_unicode: false,
    }));

    let muted = Arc::new(AtomicBool::new(false));
    let mut channels_status = ChannelStatus {
        cliprdr: Some("enabled".into()),
        disp: Some("enabled".into()),
        egfx: Some("enabled".into()),
        ..Default::default()
    };

    let (rdpdr_opt, rdpdr_msg) = build_rdpdr_channel(&bootstrap.drives, &computer_name);
    channels_status.rdpdr = rdpdr_msg;
    let rdpsnd = Rdpsnd::new(Box::new(MuteableRdpsndBackend::new(
        bootstrap.rdp_audio,
        muted.clone(),
        &mut channels_status.rdpsnd,
    )));

    let drdynvc = DrdynvcClient::new()
        .with_dynamic_channel(GraphicsPipelineClient::new(Box::new(NoopGfxHandler), None))
        .with_dynamic_channel(DisplayControlClient::new(|_| Ok(Vec::new())));

    let mut connector = ClientConnector::new(config.clone(), client_addr)
        .with_static_channel(cliprdr)
        .with_static_channel(drdynvc)
        .with_static_channel(rdpsnd);
    if let Some(rdpdr) = rdpdr_opt {
        connector = connector.with_static_channel(rdpdr);
    }

    let mut framed = TokioFramed::new(tcp);
    let should_upgrade = ironrdp_tokio::connect_begin(&mut framed, &mut connector)
        .await
        .map_err(|e| anyhow::anyhow!("RDP connect_begin: {e}"))?;

    emit_status(&out_tx, "tls_handshake", None, None, None, None, None).await;
    let initial_stream = framed.into_inner_no_leftover();

    let cert_failure: Arc<Mutex<Option<(String, String)>>> = Arc::new(Mutex::new(None));
    let (tls_stream, tls_cert) = if bootstrap.ignore_cert {
        ironrdp_tls::upgrade_with_certificate_validation(
            initial_stream,
            &bootstrap.host,
            CertificateValidation::DangerouslyAcceptInvalidCertificate,
        )
        .await
        .map_err(|e| anyhow::anyhow!("TLS handshake failed: {e}"))?
    } else {
        let cert_failure_cb = cert_failure.clone();
        let cb: CertificateValidationCallback = Arc::new(move |der, _ep, err| {
            let fp = format_sha256_colon(&Sha256::digest(der));
            if let Ok(mut guard) = cert_failure_cb.lock() {
                *guard = Some((fp, err.to_string()));
            }
            false
        });
        match ironrdp_tls::upgrade_with_certificate_validation_callback(
            initial_stream,
            &bootstrap.host,
            cb,
        )
        .await
        {
            Ok(pair) => pair,
            Err(e) => {
                let captured = cert_failure.lock().ok().and_then(|g| g.clone());
                if let Some((fp, reason)) = captured {
                    emit_status(
                        &out_tx,
                        "disconnected",
                        Some(format!("TLS certificate untrusted: {reason}")),
                        Some(fp),
                        Some(false),
                        None,
                        None,
                    )
                    .await;
                }
                return Err(anyhow::anyhow!("TLS certificate validation failed: {e}"));
            }
        }
    };

    let cert_sha256 = {
        use ironrdp_tls::extract_tls_server_public_key;
        let _ = extract_tls_server_public_key(&tls_cert);
        use x509_cert::der::Encode as _;
        tls_cert
            .to_der()
            .ok()
            .map(|der| format_sha256_colon(&Sha256::digest(&der)))
    };

    let server_public_key = ironrdp_tls::extract_tls_server_public_key(&tls_cert)
        .context("missing server public key in TLS certificate")?
        .to_vec();

    emit_status(
        &out_tx,
        "auth",
        None,
        cert_sha256.clone(),
        Some(bootstrap.ignore_cert),
        None,
        None,
    )
    .await;

    let upgraded = ironrdp_tokio::mark_as_upgraded(should_upgrade, &mut connector);
    let mut upgraded_framed = TokioFramed::new(tls_stream);
    let mut net_client = NoopNetworkClient;
    let outcome = ironrdp_tokio::connect_finalize(
        upgraded,
        connector,
        &mut upgraded_framed,
        &mut net_client,
        ServerName::new(bootstrap.host.clone()),
        server_public_key,
        None,
    )
    .await
    .map_err(|e| anyhow::anyhow!("RDP auth/finalize failed: {e}"))?;

    let mut conn = outcome
        .into_connected()
        .map_err(|e| anyhow::anyhow!("RDP redirection not supported: {e}"))?;

    // Clear password stored in local config copy now that auth completed.
    config.credentials = Credentials::UsernamePassword {
        username: String::new(),
        password: String::new(),
    };

    let mut fb_w = conn.desktop_size.width;
    let mut fb_h = conn.desktop_size.height;
    let mut image = DecodedImage::new(PixelFormat::RgbA32, fb_w, fb_h);
    let _ = out_tx.send(encode_resize(fb_w, fb_h)).await;

    let mut active_stage = ActiveStageBuilder {
        static_channels: std::mem::replace(&mut conn.static_channels, StaticChannelSet::new()),
        user_channel_id: conn.user_channel_id,
        io_channel_id: conn.io_channel_id,
        message_channel_id: conn.message_channel_id,
        share_id: conn.share_id,
        compression_type: conn.compression_type,
        enable_server_pointer: conn.enable_server_pointer,
        pointer_software_rendering: conn.pointer_software_rendering,
    }
    .build();

    emit_status(
        &out_tx,
        "ready",
        None,
        cert_sha256.clone(),
        Some(bootstrap.ignore_cert),
        Some(channels_status.clone()),
        None,
    )
    .await;

    let mut pipeline = DirtyPipeline::default();
    let mut local_clipboard = String::new();
    let mut mouse_buttons_state: u8 = 0;
    let mut frames_in_window: u32 = 0;
    let mut telemetry_tick = tokio::time::interval(Duration::from_secs(2));
    telemetry_tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);

    loop {
        while let Ok(ev) = clip_rx.try_recv() {
            match ev {
                ClipEvent::RequestInitialCopy => {
                    if !local_clipboard.is_empty() {
                        if let Some(clip) = active_stage.get_svc_processor_mut::<CliprdrClient>() {
                            let formats =
                                vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)];
                            if let Ok(msgs) = clip.initiate_copy(&formats) {
                                if let Ok(frame) = active_stage.process_svc_processor_messages(msgs)
                                {
                                    ironrdp_tokio::FramedWrite::write_all(
                                        &mut upgraded_framed,
                                        &frame,
                                    )
                                    .await?;
                                }
                            }
                        }
                    }
                }
                ClipEvent::RemoteText(payload) => {
                    if payload.is_empty() {
                        if let Some(clip) = active_stage.get_svc_processor_mut::<CliprdrClient>() {
                            if let Ok(msgs) = clip.initiate_paste(ClipboardFormatId::CF_UNICODETEXT)
                            {
                                if let Ok(frame) = active_stage.process_svc_processor_messages(msgs)
                                {
                                    ironrdp_tokio::FramedWrite::write_all(
                                        &mut upgraded_framed,
                                        &frame,
                                    )
                                    .await?;
                                }
                            }
                        }
                    } else if let Some(text) = payload.strip_prefix('\x01') {
                        let _ = out_tx.send(encode_clipboard_text(text)).await;
                    }
                }
                ClipEvent::FormatDataRequest(req) => {
                    if req.format == ClipboardFormatId::CF_UNICODETEXT {
                        let mut utf16 = Vec::with_capacity((local_clipboard.len() + 1) * 2);
                        for u in local_clipboard.encode_utf16() {
                            utf16.extend_from_slice(&u.to_le_bytes());
                        }
                        utf16.extend_from_slice(&[0, 0]);
                        let resp = OwnedFormatDataResponse::new_data(utf16);
                        if let Some(clip) = active_stage.get_svc_processor_mut::<CliprdrClient>() {
                            if let Ok(msgs) = clip.submit_format_data(resp) {
                                if let Ok(frame) = active_stage.process_svc_processor_messages(msgs)
                                {
                                    ironrdp_tokio::FramedWrite::write_all(
                                        &mut upgraded_framed,
                                        &frame,
                                    )
                                    .await?;
                                }
                            }
                        }
                    }
                }
            }
        }

        tokio::select! {
            _ = telemetry_tick.tick() => {
                let fps = frames_in_window / 2;
                frames_in_window = 0;
                emit_status(
                    &out_tx,
                    "ready",
                    None,
                    None,
                    None,
                    None,
                    Some(SessionMetrics {
                        rtt_ms: None,
                        fps: Some(fps),
                        dropped_frames: Some(pipeline.dropped_frames),
                    }),
                ).await;
            }
            msg = in_rx.recv() => {
                let Some(msg) = msg else { break };
                match msg {
                    ClientMessage::FrameAck { frame_id } => {
                        pipeline.on_frame_ack(frame_id);
                    }
                    ClientMessage::KeyEvent { down, code, unicode_cp, flags } => {
                        let mut kflags = if down { KeyboardFlags::empty() } else { KeyboardFlags::RELEASE };
                        let event = if (flags & KEY_FLAG_UNICODE) != 0 && unicode_cp != 0 && unicode_cp <= u16::MAX as u32 {
                            FastPathInputEvent::UnicodeKeyboardEvent(kflags, unicode_cp as u16)
                        } else {
                            if (flags & KEY_FLAG_EXTENDED) != 0 {
                                kflags |= KeyboardFlags::EXTENDED;
                            }
                            FastPathInputEvent::KeyboardEvent(kflags, (code & 0xFF) as u8)
                        };
                        for frame in encode_fastpath_input(&[event])? {
                            ironrdp_tokio::FramedWrite::write_all(&mut upgraded_framed, &frame).await?;
                        }
                    }
                    ClientMessage::PointerEvent { x, y, buttons, wheel_x, wheel_y } => {
                        let mut events = Vec::new();
                        let diff = buttons ^ mouse_buttons_state;
                        if diff == 0 {
                            events.push(FastPathInputEvent::MouseEvent(MousePdu {
                                flags: PointerFlags::MOVE,
                                number_of_wheel_rotation_units: 0,
                                x_position: x,
                                y_position: y,
                            }));
                        } else {
                            for (bit, flag) in [
                                (0x01u8, PointerFlags::LEFT_BUTTON),
                                (0x02u8, PointerFlags::RIGHT_BUTTON),
                                (0x04u8, PointerFlags::MIDDLE_BUTTON_OR_WHEEL),
                            ] {
                                if (diff & bit) != 0 {
                                    let is_down = (buttons & bit) != 0;
                                    let f = if is_down { flag | PointerFlags::DOWN } else { flag };
                                    events.push(FastPathInputEvent::MouseEvent(MousePdu {
                                        flags: f,
                                        number_of_wheel_rotation_units: 0,
                                        x_position: x,
                                        y_position: y,
                                    }));
                                }
                            }
                            for (bit, flag) in [
                                (0x08u8, ironrdp_pdu::input::mouse_x::PointerXFlags::BUTTON1),
                                (0x10u8, ironrdp_pdu::input::mouse_x::PointerXFlags::BUTTON2),
                            ] {
                                if (diff & bit) != 0 {
                                    let is_down = (buttons & bit) != 0;
                                    let f = if is_down {
                                        flag | ironrdp_pdu::input::mouse_x::PointerXFlags::DOWN
                                    } else {
                                        flag
                                    };
                                    events.push(FastPathInputEvent::MouseEventEx(MouseXPdu {
                                        flags: f,
                                        x_position: x,
                                        y_position: y,
                                    }));
                                }
                            }
                            mouse_buttons_state = buttons;
                        }
                        if wheel_y != 0 {
                            events.push(FastPathInputEvent::MouseEvent(MousePdu {
                                flags: PointerFlags::VERTICAL_WHEEL,
                                number_of_wheel_rotation_units: wheel_y.clamp(-256, 255),
                                x_position: x,
                                y_position: y,
                            }));
                        }
                        if wheel_x != 0 {
                            events.push(FastPathInputEvent::MouseEvent(MousePdu {
                                flags: PointerFlags::HORIZONTAL_WHEEL,
                                number_of_wheel_rotation_units: wheel_x.clamp(-256, 255),
                                x_position: x,
                                y_position: y,
                            }));
                        }
                        if !events.is_empty() {
                            for frame in encode_fastpath_input(&events)? {
                                ironrdp_tokio::FramedWrite::write_all(&mut upgraded_framed, &frame).await?;
                            }
                        }
                    }
                    ClientMessage::RequestResize { width, height } => {
                        let (adj_w, adj_h) = MonitorLayoutEntry::adjust_display_size(u32::from(width), u32::from(height));
                        if let Some(Ok(frame)) = active_stage.encode_resize(adj_w, adj_h, None, None) {
                            ironrdp_tokio::FramedWrite::write_all(&mut upgraded_framed, &frame).await?;
                        }
                    }
                    ClientMessage::ClipboardText(text) => {
                        local_clipboard = text;
                        if let Some(clip) = active_stage.get_svc_processor_mut::<CliprdrClient>() {
                            let formats = vec![ClipboardFormat::new(ClipboardFormatId::CF_UNICODETEXT)];
                            if let Ok(msgs) = clip.initiate_copy(&formats) {
                                if let Ok(frame) = active_stage.process_svc_processor_messages(msgs) {
                                    ironrdp_tokio::FramedWrite::write_all(&mut upgraded_framed, &frame).await?;
                                }
                            }
                        }
                    }
                    ClientMessage::Action(act) => match act {
                        ACTION_CTRL_ALT_DEL => {
                            let cad = [
                                FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x1D), // LCtrl
                                FastPathInputEvent::KeyboardEvent(KeyboardFlags::empty(), 0x38), // LAlt
                                FastPathInputEvent::KeyboardEvent(KeyboardFlags::EXTENDED, 0x53), // Del
                                FastPathInputEvent::KeyboardEvent(KeyboardFlags::EXTENDED | KeyboardFlags::RELEASE, 0x53),
                                FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x38),
                                FastPathInputEvent::KeyboardEvent(KeyboardFlags::RELEASE, 0x1D),
                            ];
                            for frame in encode_fastpath_input(&cad)? {
                                ironrdp_tokio::FramedWrite::write_all(&mut upgraded_framed, &frame).await?;
                            }
                        }
                        ACTION_AUDIO_MUTE_OFF => muted.store(false, Ordering::Relaxed),
                        ACTION_AUDIO_MUTE_ON => muted.store(true, Ordering::Relaxed),
                        ACTION_VISIBLE_OFF => pipeline.set_visible(false),
                        ACTION_VISIBLE_ON => {
                            pipeline.set_visible(true);
                            pipeline.mark_dirty(DirtyRect { x: 0, y: 0, w: fb_w, h: fb_h }, fb_w, fb_h);
                        }
                        _ => {}
                    }
                }
            }
            pdu = upgraded_framed.read_pdu() => {
                let (action, payload) = pdu.map_err(|e| anyhow::anyhow!("RDP read failed: {e}"))?;
                let outputs = active_stage
                    .process(&mut image, action, &payload, None)
                    .map_err(|e| anyhow::anyhow!("RDP process failed: {e}"))?;

                let mut should_break = false;
                for out in outputs {
                    match out {
                        ActiveStageOutput::ResponseFrame(frame) => {
                            ironrdp_tokio::FramedWrite::write_all(&mut upgraded_framed, &frame).await?;
                        }
                        ActiveStageOutput::GraphicsUpdate(region) => {
                            let w = region.right.saturating_sub(region.left).saturating_add(1);
                            let h = region.bottom.saturating_sub(region.top).saturating_add(1);
                            pipeline.mark_dirty(DirtyRect { x: region.left, y: region.top, w, h }, fb_w, fb_h);
                            frames_in_window = frames_in_window.saturating_add(1);
                        }
                        ActiveStageOutput::PointerDefault => {
                            let _ = out_tx.send(encode_cursor(0, 0, 0, 0, 0, &[])).await;
                        }
                        ActiveStageOutput::PointerHidden => {
                            let _ = out_tx.send(encode_cursor(1, 0, 0, 0, 0, &[])).await;
                        }
                        ActiveStageOutput::PointerBitmap(ptr) => {
                            let _ = out_tx.send(encode_cursor(
                                2,
                                ptr.hotspot_x,
                                ptr.hotspot_y,
                                ptr.width,
                                ptr.height,
                                &ptr.bitmap_data,
                            )).await;
                        }
                        ActiveStageOutput::DeactivateAll => {
                            let mut activation: ConnectionActivationSequence =
                                conn.activation_factory.create();
                            let mut buf = WriteBuf::new();
                            while !matches!(
                                activation.connection_activation_state(),
                                ConnectionActivationState::Finalized { .. }
                            ) {
                                ironrdp_tokio::single_sequence_step(&mut upgraded_framed, &mut activation, &mut buf)
                                    .await
                                    .map_err(|e| anyhow::anyhow!("RDP reactivation failed: {e}"))?;
                            }
                            if let ConnectionActivationState::Finalized {
                                desktop_size,
                                share_id,
                                static_channel_chunk_size,
                                enable_server_pointer,
                                pointer_software_rendering,
                                ..
                            } = activation.connection_activation_state() {
                                fb_w = desktop_size.width;
                                fb_h = desktop_size.height;
                                image = DecodedImage::new(PixelFormat::RgbA32, fb_w, fb_h);
                                let _ = out_tx.send(encode_resize(fb_w, fb_h)).await;
                                active_stage.set_share_id(share_id);
                                active_stage.reactivate(
                                    conn.io_channel_id,
                                    conn.user_channel_id,
                                    share_id,
                                    enable_server_pointer,
                                    pointer_software_rendering,
                                    static_channel_chunk_size,
                                );
                            }
                        }
                        ActiveStageOutput::Terminate(reason) => {
                            tracing::info!(?reason, "RDP terminated");
                            should_break = true;
                        }
                        _ => {}
                    }
                }
                if should_break {
                    break;
                }
            }
        }

        if pipeline.can_emit() {
            for frame in pipeline.drain_frames(image.data(), fb_w, fb_h) {
                if out_tx.send(frame).await.is_err() {
                    return Ok(());
                }
            }
        }
    }

    let _ = Instant::now();
    Ok(())
}
