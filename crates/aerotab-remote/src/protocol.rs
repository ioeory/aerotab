use serde::{Deserialize, Serialize};
use zeroize::Zeroize;

pub const MAX_FRAME_PAYLOAD: usize = 512 * 1024;
pub const MAX_IN_FLIGHT_FRAMES: u32 = 2;

pub const OP_FRAME_RECT: u8 = 0x01;
pub const OP_RESIZE: u8 = 0x02;
pub const OP_CLIPBOARD_TEXT: u8 = 0x03;
pub const OP_STATUS_JSON: u8 = 0x04;
pub const OP_CURSOR: u8 = 0x05;

pub const OP_FRAME_ACK: u8 = 0x10;
pub const OP_KEY_EVENT: u8 = 0x11;
pub const OP_POINTER_EVENT: u8 = 0x12;
pub const OP_REQUEST_RESIZE: u8 = 0x13;
pub const OP_CLIENT_CLIPBOARD_TEXT: u8 = 0x14;
pub const OP_ACTION: u8 = 0x15;

pub const CODEC_RGBA: u8 = 0;
pub const CODEC_LZ4_RGBA: u8 = 1;
#[allow(dead_code)]
pub const CODEC_H264_ANNEXB: u8 = 2;

pub const ACTION_CTRL_ALT_DEL: u8 = 1;
pub const ACTION_AUDIO_MUTE_OFF: u8 = 2;
pub const ACTION_AUDIO_MUTE_ON: u8 = 3;
pub const ACTION_VISIBLE_OFF: u8 = 4;
pub const ACTION_VISIBLE_ON: u8 = 5;

pub const KEY_FLAG_EXTENDED: u8 = 0x01;
pub const KEY_FLAG_UNICODE: u8 = 0x02;

#[derive(Debug, Clone, Deserialize)]
pub struct DriveShare {
    pub name: String,
    pub path: String,
    #[serde(default)]
    pub read_only: bool,
}

#[derive(Debug, Deserialize)]
pub struct HelperBootstrap {
    pub host: String,
    pub port: u16,
    pub kind: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub domain: String,
    #[serde(default)]
    pub password: String,
    #[serde(default)]
    pub ignore_cert: bool,
    #[serde(default = "default_true")]
    pub rdp_audio: bool,
    #[serde(default)]
    pub drives: Vec<DriveShare>,
    #[serde(default = "default_width")]
    pub width: u16,
    #[serde(default = "default_height")]
    pub height: u16,
    pub ws_token: String,
    #[serde(default)]
    #[allow(dead_code)]
    pub allow_h264: bool,
    #[serde(default)]
    pub computer_name: String,
}

impl HelperBootstrap {
    pub fn zeroize_secrets(&mut self) {
        self.password.zeroize();
        self.ws_token.zeroize();
    }
}

fn default_true() -> bool {
    true
}
fn default_width() -> u16 {
    1280
}
fn default_height() -> u16 {
    800
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ChannelStatus {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rdpdr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rdpsnd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cliprdr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub disp: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub egfx: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct SessionMetrics {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub rtt_ms: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fps: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dropped_frames: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StatusPayload {
    pub stage: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cert_sha256: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tls_verify_skipped: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub channels: Option<ChannelStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metrics: Option<SessionMetrics>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClientMessage {
    FrameAck {
        frame_id: u32,
    },
    KeyEvent {
        down: bool,
        code: u32,
        unicode_cp: u32,
        flags: u8,
    },
    PointerEvent {
        x: u16,
        y: u16,
        buttons: u8,
        wheel_x: i16,
        wheel_y: i16,
    },
    RequestResize {
        width: u16,
        height: u16,
    },
    ClipboardText(String),
    Action(u8),
}

pub fn decode_client_message(buf: &[u8]) -> Option<ClientMessage> {
    let op = *buf.first()?;
    match op {
        OP_FRAME_ACK if buf.len() >= 5 => {
            let frame_id = u32::from_be_bytes(buf[1..5].try_into().ok()?);
            Some(ClientMessage::FrameAck { frame_id })
        }
        OP_KEY_EVENT if buf.len() >= 11 => {
            let down = buf[1] != 0;
            let code = u32::from_be_bytes(buf[2..6].try_into().ok()?);
            let unicode_cp = u32::from_be_bytes(buf[6..10].try_into().ok()?);
            let flags = buf[10];
            Some(ClientMessage::KeyEvent {
                down,
                code,
                unicode_cp,
                flags,
            })
        }
        OP_POINTER_EVENT if buf.len() >= 10 => {
            let x = u16::from_be_bytes(buf[1..3].try_into().ok()?);
            let y = u16::from_be_bytes(buf[3..5].try_into().ok()?);
            let buttons = buf[5];
            let wheel_x = i16::from_be_bytes(buf[6..8].try_into().ok()?);
            let wheel_y = i16::from_be_bytes(buf[8..10].try_into().ok()?);
            Some(ClientMessage::PointerEvent {
                x,
                y,
                buttons,
                wheel_x,
                wheel_y,
            })
        }
        OP_REQUEST_RESIZE if buf.len() >= 5 => {
            let width = u16::from_be_bytes(buf[1..3].try_into().ok()?);
            let height = u16::from_be_bytes(buf[3..5].try_into().ok()?);
            Some(ClientMessage::RequestResize { width, height })
        }
        OP_CLIENT_CLIPBOARD_TEXT => {
            let text = std::str::from_utf8(&buf[1..]).ok()?.to_string();
            Some(ClientMessage::ClipboardText(text))
        }
        OP_ACTION if buf.len() >= 2 => Some(ClientMessage::Action(buf[1])),
        _ => None,
    }
}

pub fn encode_frame_rect(
    x: u16,
    y: u16,
    w: u16,
    h: u16,
    codec: u8,
    frame_id: u32,
    payload: &[u8],
) -> Vec<u8> {
    let mut out = Vec::with_capacity(14 + payload.len());
    out.push(OP_FRAME_RECT);
    out.extend_from_slice(&x.to_be_bytes());
    out.extend_from_slice(&y.to_be_bytes());
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&h.to_be_bytes());
    out.push(codec);
    out.extend_from_slice(&frame_id.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn encode_resize(width: u16, height: u16) -> Vec<u8> {
    let mut out = Vec::with_capacity(5);
    out.push(OP_RESIZE);
    out.extend_from_slice(&width.to_be_bytes());
    out.extend_from_slice(&height.to_be_bytes());
    out
}

pub fn encode_clipboard_text(text: &str) -> Vec<u8> {
    let mut out = Vec::with_capacity(1 + text.len());
    out.push(OP_CLIPBOARD_TEXT);
    out.extend_from_slice(text.as_bytes());
    out
}

pub fn encode_status_json(status: &StatusPayload) -> Vec<u8> {
    let json = serde_json::to_vec(status).unwrap_or_else(|_| b"{}".to_vec());
    let mut out = Vec::with_capacity(1 + json.len());
    out.push(OP_STATUS_JSON);
    out.extend_from_slice(&json);
    out
}

pub fn encode_cursor(kind: u8, hot_x: u16, hot_y: u16, w: u16, h: u16, rgba: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(10 + rgba.len());
    out.push(OP_CURSOR);
    out.push(kind);
    out.extend_from_slice(&hot_x.to_be_bytes());
    out.extend_from_slice(&hot_y.to_be_bytes());
    out.extend_from_slice(&w.to_be_bytes());
    out.extend_from_slice(&h.to_be_bytes());
    out.extend_from_slice(rgba);
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DirtyRect {
    pub x: u16,
    pub y: u16,
    pub w: u16,
    pub h: u16,
}

impl DirtyRect {
    pub fn union(self, other: Self) -> Self {
        let x1 = self.x.min(other.x);
        let y1 = self.y.min(other.y);
        let x2 = self
            .x
            .saturating_add(self.w)
            .max(other.x.saturating_add(other.w));
        let y2 = self
            .y
            .saturating_add(self.h)
            .max(other.y.saturating_add(other.h));
        Self {
            x: x1,
            y: y1,
            w: x2.saturating_sub(x1),
            h: y2.saturating_sub(y1),
        }
    }
}

/// Latest-wins dirty-rect coalescer with credit-based `FrameAck` backpressure.
#[derive(Debug)]
pub struct DirtyPipeline {
    pending: Option<DirtyRect>,
    visible: bool,
    in_flight: u32,
    next_frame_id: u32,
    pub dropped_frames: u64,
}

impl Default for DirtyPipeline {
    fn default() -> Self {
        Self {
            pending: None,
            visible: true,
            in_flight: 0,
            next_frame_id: 1,
            dropped_frames: 0,
        }
    }
}

impl DirtyPipeline {
    pub fn mark_dirty(&mut self, rect: DirtyRect, fb_w: u16, fb_h: u16) {
        if rect.w == 0 || rect.h == 0 || fb_w == 0 || fb_h == 0 {
            return;
        }
        let x = rect.x.min(fb_w);
        let y = rect.y.min(fb_h);
        let w = rect.w.min(fb_w.saturating_sub(x));
        let h = rect.h.min(fb_h.saturating_sub(y));
        if w == 0 || h == 0 {
            return;
        }
        let clipped = DirtyRect { x, y, w, h };
        self.pending = Some(match self.pending {
            Some(prev) => {
                self.dropped_frames = self.dropped_frames.saturating_add(1);
                prev.union(clipped)
            }
            None => clipped,
        });
    }

    pub fn set_visible(&mut self, visible: bool) {
        self.visible = visible;
    }

    pub fn on_frame_ack(&mut self, _frame_id: u32) {
        self.in_flight = self.in_flight.saturating_sub(1);
    }

    pub fn can_emit(&self) -> bool {
        self.visible && self.pending.is_some() && self.in_flight < MAX_IN_FLIGHT_FRAMES
    }

    /// Extracts coalesced dirty rect and returns chunked WS frames (each <= `MAX_FRAME_PAYLOAD` + header).
    pub fn drain_frames(&mut self, rgba: &[u8], fb_w: u16, fb_h: u16) -> Vec<Vec<u8>> {
        if !self.can_emit() {
            return Vec::new();
        }
        let Some(rect) = self.pending.take() else {
            return Vec::new();
        };
        let frame_id = self.next_frame_id;
        self.next_frame_id = self.next_frame_id.wrapping_add(1).max(1);
        self.in_flight = self.in_flight.saturating_add(1);
        encode_rgba_rect_chunks(rgba, fb_w, fb_h, rect, frame_id)
    }
}

/// Slices a dirty rectangle into horizontal bands so every encoded message stays <= `MAX_FRAME_PAYLOAD`.
pub fn encode_rgba_rect_chunks(
    rgba: &[u8],
    fb_w: u16,
    fb_h: u16,
    rect: DirtyRect,
    frame_id: u32,
) -> Vec<Vec<u8>> {
    if rect.w == 0 || rect.h == 0 || fb_w == 0 || fb_h == 0 {
        return Vec::new();
    }
    let fb_stride = usize::from(fb_w) * 4;
    if rgba.len() < fb_stride * usize::from(fb_h) {
        return Vec::new();
    }
    let row_bytes = usize::from(rect.w) * 4;
    let max_rows_per_band = (MAX_FRAME_PAYLOAD / row_bytes.max(1))
        .max(1)
        .min(usize::from(rect.h));
    let mut frames = Vec::new();
    let mut y_off = 0usize;
    while y_off < usize::from(rect.h) {
        let rows = (usize::from(rect.h) - y_off).min(max_rows_per_band);
        let mut raw = Vec::with_capacity(rows * row_bytes);
        for row in 0..rows {
            let src_y = usize::from(rect.y) + y_off + row;
            let src_start = src_y * fb_stride + usize::from(rect.x) * 4;
            raw.extend_from_slice(&rgba[src_start..src_start + row_bytes]);
        }
        let band_y = rect
            .y
            .saturating_add(u16::try_from(y_off).unwrap_or(u16::MAX));
        let band_h = u16::try_from(rows).unwrap_or(u16::MAX);
        // Only compress non-trivial tiles, and never emit compressed payloads larger than raw or MAX_FRAME_PAYLOAD.
        if raw.len() >= 2048 {
            let compressed = lz4_flex::block::compress(&raw);
            if compressed.len() < raw.len() && compressed.len() <= MAX_FRAME_PAYLOAD {
                frames.push(encode_frame_rect(
                    rect.x,
                    band_y,
                    rect.w,
                    band_h,
                    CODEC_LZ4_RGBA,
                    frame_id,
                    &compressed,
                ));
                y_off += rows;
                continue;
            }
        }
        frames.push(encode_frame_rect(
            rect.x, band_y, rect.w, band_h, CODEC_RGBA, frame_id, &raw,
        ));
        y_off += rows;
    }
    frames
}

pub fn format_sha256_colon(digest: &[u8]) -> String {
    digest
        .iter()
        .map(|b| format!("{b:02X}"))
        .collect::<Vec<_>>()
        .join(":")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn client_message_roundtrip_and_bounds() {
        let mut ack = vec![OP_FRAME_ACK];
        ack.extend_from_slice(&42u32.to_be_bytes());
        assert_eq!(
            decode_client_message(&ack),
            Some(ClientMessage::FrameAck { frame_id: 42 })
        );

        let mut key = vec![OP_KEY_EVENT, 1];
        key.extend_from_slice(&0x1Cu32.to_be_bytes());
        key.extend_from_slice(&0u32.to_be_bytes());
        key.push(KEY_FLAG_EXTENDED);
        assert_eq!(
            decode_client_message(&key),
            Some(ClientMessage::KeyEvent {
                down: true,
                code: 0x1C,
                unicode_cp: 0,
                flags: KEY_FLAG_EXTENDED,
            })
        );

        assert_eq!(
            decode_client_message(&[OP_ACTION, ACTION_CTRL_ALT_DEL]),
            Some(ClientMessage::Action(ACTION_CTRL_ALT_DEL))
        );
        assert_eq!(decode_client_message(&[]), None);
    }

    #[test]
    fn dirty_pipeline_coalesces_and_respects_backpressure_and_visibility() {
        let w = 1920u16;
        let h = 1080u16;
        let fb = vec![0x7Au8; usize::from(w) * usize::from(h) * 4];
        let mut pipe = DirtyPipeline::default();

        // Coalesce multiple dirty rects into bounding box.
        pipe.mark_dirty(
            DirtyRect {
                x: 10,
                y: 10,
                w: 20,
                h: 20,
            },
            w,
            h,
        );
        pipe.mark_dirty(
            DirtyRect {
                x: 40,
                y: 50,
                w: 10,
                h: 15,
            },
            w,
            h,
        );
        assert_eq!(pipe.dropped_frames, 1);

        let frames1 = pipe.drain_frames(&fb, w, h);
        assert_eq!(frames1.len(), 1);
        assert!(frames1[0].len() <= MAX_FRAME_PAYLOAD + 14);

        // Emit second unacked frame (limit = 2).
        pipe.mark_dirty(DirtyRect { x: 0, y: 0, w, h }, w, h);
        let frames2 = pipe.drain_frames(&fb, w, h);
        assert!(
            frames2.len() > 1,
            "full 1080p frame must split across <=512 KiB chunks"
        );
        for f in &frames2 {
            assert!(f.len() <= MAX_FRAME_PAYLOAD + 14);
        }

        // Third frame blocked until FrameAck arrives.
        pipe.mark_dirty(
            DirtyRect {
                x: 0,
                y: 0,
                w: 10,
                h: 10,
            },
            w,
            h,
        );
        assert!(!pipe.can_emit());
        assert!(pipe.drain_frames(&fb, w, h).is_empty());

        pipe.on_frame_ack(1);
        assert!(pipe.can_emit());

        // Hidden tab pauses emission while preserving dirty region.
        pipe.set_visible(false);
        assert!(!pipe.can_emit());
        pipe.set_visible(true);
        assert!(!pipe.drain_frames(&fb, w, h).is_empty());
    }
}
