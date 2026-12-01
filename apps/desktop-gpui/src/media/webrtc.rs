//! WebRTC-only device hosts: an Expo Simulator's serve-sim, or a serve-emu that advertises the
//! transport (`readWebRtc` in `client-runtime/src/device/stream.ts`). A receive-only peer
//! (webrtc-rs) offers H.264 with every candidate it gathered, since serve-sim takes no
//! trickled ICE; the RTP it gets back is reassembled into access units for the platform
//! decoder, as the stream's other paths feed it.

use super::device_stream::{Access, Target, device_query};
use super::{Decoder, Sink};
use crate::i18n::{t, t_with};
use async_trait::async_trait;
use rtc::rtcp::payload_feedbacks::picture_loss_indication::PictureLossIndication;
use rtc::rtp::codec::h264::H264Packet;
use rtc::rtp::packetizer::Depacketizer;
use rtc::rtp_transceiver::rtp_sender::{RTCPFeedback, RTCRtpCodec, RTCRtpCodecParameters, RtpCodecKind};
use serde_json::{Value, json};
use std::sync::Arc;
use std::time::{Duration, Instant};
use webrtc::media_stream::track_remote::{TrackRemote, TrackRemoteEvent};
use webrtc::peer_connection::{
    MediaEngine, PeerConnection, PeerConnectionBuilder, PeerConnectionEventHandler, RTCConfigurationBuilder,
    RTCIceGatheringState, RTCIceServer, RTCIceTransportPolicy, RTCPeerConnectionState, RTCSessionDescription,
    Registry, register_default_interceptors,
};
use webrtc::rtp_transceiver::{RTCRtpTransceiverDirection, RTCRtpTransceiverInit};

/// `ICE_GATHERING_TIMEOUT_MS`, and the longest a retry waits (`ICE_GATHERING_MAX_TIMEOUT_MS`).
pub const GATHERING: Duration = Duration::from_secs(2);
const GATHERING_MAX: Duration = Duration::from_secs(4);
/// `WEBRTC_STALL_TIMEOUT_MS`: a feed that shows no frame this long reconnects.
const STALL: Duration = Duration::from_secs(15);
/// How often a decoder waiting for a keyframe asks for one.
const KEYFRAME_REQUEST: Duration = Duration::from_secs(1);

/// `webRtcSettingsSchema`: the hub's ICE servers and policy.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Settings {
    pub ice_servers: Vec<(Vec<String>, String, String)>,
    pub relay_only: bool,
}

/// `probeStreamSettings`' reading of the hub's `/api`: whether it streams WebRTC only, and its
/// settings (`streamSettings` from Expo, `stream` otherwise).
pub fn parse_settings(api: &Value) -> Option<(bool, Settings)> {
    let settings = api.get("streamSettings").or_else(|| api.get("stream"))?;
    if !settings.is_object() {
        return None;
    }
    let mut ice_servers = Vec::new();
    if let Some(servers) = settings.get("iceServers") {
        for server in servers.as_array()? {
            let urls = match server.get("urls")? {
                Value::String(url) => vec![url.clone()],
                Value::Array(urls) => urls.iter().map(|u| u.as_str().map(str::to_owned)).collect::<Option<_>>()?,
                _ => return None,
            };
            let text = |key: &str| match server.get(key) {
                None => Some(String::new()),
                Some(Value::String(value)) => Some(value.clone()),
                Some(_) => None,
            };
            ice_servers.push((urls, text("username")?, text("credential")?));
        }
    }
    let relay_only = match settings.get("iceTransportPolicy") {
        None => false,
        Some(Value::String(policy)) if policy == "all" => false,
        Some(Value::String(policy)) if policy == "relay" => true,
        Some(_) => return None,
    };
    let webrtc = settings.get("transport").and_then(Value::as_str) == Some("webrtc");
    Some((webrtc, Settings { ice_servers, relay_only }))
}

/// What one RTP packet finished, if anything.
#[derive(Debug, PartialEq)]
pub enum Assembled {
    /// A whole access unit in Annex B, and whether it holds an IDR slice.
    Unit(Vec<u8>, bool),
    /// A unit lost a packet; the decoder needs a keyframe before the next one decodes.
    Lost,
}

/// H.264 over RTP (RFC 6184) back into access units: a unit ends at its marker bit, or when a
/// packet with a new timestamp starts the next one.
#[derive(Default)]
pub struct Assembler {
    depacketizer: H264Packet,
    unit: Vec<u8>,
    timestamp: Option<u32>,
    next_sequence: Option<u16>,
    broken: bool,
}

fn idr(unit: &[u8]) -> bool {
    let mut at = 0;
    while at + 3 < unit.len() {
        if unit[at..at + 3] == [0, 0, 1] {
            if unit[at + 3] & 0x1f == 5 {
                return true;
            }
            at += 3;
        } else {
            at += 1;
        }
    }
    false
}

impl Assembler {
    fn finish(&mut self) -> Option<Assembled> {
        let unit = std::mem::take(&mut self.unit);
        let broken = std::mem::replace(&mut self.broken, false);
        self.timestamp = None;
        if broken {
            return Some(Assembled::Lost);
        }
        if unit.is_empty() {
            return None;
        }
        let key = idr(&unit);
        Some(Assembled::Unit(unit, key))
    }

    pub fn push(&mut self, sequence: u16, timestamp: u32, marker: bool, payload: &bytes::Bytes) -> Vec<Assembled> {
        let mut out = Vec::new();
        if self.timestamp.is_some_and(|current| current != timestamp) {
            out.extend(self.finish());
        }
        if self.next_sequence.is_some_and(|next| next != sequence) {
            self.broken = true;
        }
        self.next_sequence = Some(sequence.wrapping_add(1));
        self.timestamp = Some(timestamp);
        match self.depacketizer.depacketize(payload) {
            Ok(nal) => self.unit.extend_from_slice(&nal),
            Err(_) => self.broken = true,
        }
        if marker {
            out.extend(self.finish());
        }
        out
    }
}

/// How a feed ended.
pub enum Ended {
    Unauthorized,
    /// Reconnect, saying why.
    Retry(String),
}

/// The H.264 profiles a browser offers first, with the feedback serve-sim answers.
fn media_engine() -> webrtc::error::Result<MediaEngine> {
    let feedback = ["goog-remb:", "ccm:fir", "nack:", "nack:pli"]
        .map(|pair| {
            let (typ, parameter) = pair.split_once(':').unwrap_or((pair, ""));
            RTCPFeedback { typ: typ.into(), parameter: parameter.into() }
        })
        .to_vec();
    let mut engine = MediaEngine::default();
    for (payload_type, profile) in [(102, "42001f"), (106, "42e01f"), (112, "4d001f"), (123, "640032")] {
        engine.register_codec(
            RTCRtpCodecParameters {
                rtp_codec: RTCRtpCodec {
                    mime_type: "video/H264".into(),
                    clock_rate: 90000,
                    channels: 0,
                    sdp_fmtp_line: format!("level-asymmetry-allowed=1;packetization-mode=1;profile-level-id={profile}"),
                    rtcp_feedback: feedback.clone(),
                },
                payload_type,
            },
            RtpCodecKind::Video,
        )?;
    }
    Ok(engine)
}

/// The peer's news, as its driver reports it.
enum News {
    Gathered,
    Failed,
    Track(Arc<dyn TrackRemote>),
}

struct Handler(async_channel::Sender<News>);

#[async_trait]
impl PeerConnectionEventHandler for Handler {
    async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
        if state == RTCIceGatheringState::Complete {
            let _ = self.0.try_send(News::Gathered);
        }
    }

    async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
        if state == RTCPeerConnectionState::Failed {
            let _ = self.0.try_send(News::Failed);
        }
    }

    async fn on_track(&self, track: Arc<dyn TrackRemote>) {
        let _ = self.0.try_send(News::Track(track));
    }
}

/// `webRtcSessionId`.
fn session_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

fn webrtc_url(access: &Access, target: &Target, action: &str) -> String {
    let device = device_query(&target.device_id);
    if target.platform == "ios" || target.serve_sim_only {
        access.http("/vendor/serve-sim", &format!("/helper/{device}/webrtc/{action}"))
    } else {
        access.http("/vendor/serve-emu", &format!("/webrtc/{action}?device={device}"))
    }
}

/// `closePeer`: the peer goes, and the hub hears the session ended, however the feed stopped.
struct Session<P: PeerConnection> {
    peer: Arc<P>,
    close_url: String,
    id: String,
}

impl<P: PeerConnection> Drop for Session<P> {
    fn drop(&mut self) {
        let (peer, url, id) = (self.peer.clone(), self.close_url.clone(), self.id.clone());
        if let Ok(runtime) = tokio::runtime::Handle::try_current() {
            runtime.spawn(async move {
                let _ = peer.close().await;
                let _ = crate::client::server_http().post(&url).json(&json!({"sessionId": id})).send().await;
            });
        }
    }
}

/// Makes the decoder a feed's frames go through (`media::h264_decoder`).
pub type MakeDecoder = dyn Fn(Arc<Sink>) -> Result<Box<dyn Decoder>, String> + Send + Sync;

/// `readWebRtc`: one feed until it fails. Frames land in `decoded`; `gathering` is how long
/// ICE may gather, which grows while no reflexive or relay candidate turns up.
pub async fn read(
    access: &Access,
    target: &Target,
    settings: &Settings,
    decoded: &Arc<Sink>,
    rotation: &(dyn Fn() -> i32 + Send + Sync),
    make_decoder: &MakeDecoder,
    gathering: &mut Duration,
) -> Ended {
    let failed = |error: webrtc::error::Error| Ended::Retry(error.to_string());
    let mut engine = match media_engine() {
        Ok(engine) => engine,
        Err(error) => return failed(error),
    };
    let registry = match register_default_interceptors(Registry::new(), &mut engine) {
        Ok(registry) => registry,
        Err(error) => return failed(error),
    };
    let ice_servers = settings
        .ice_servers
        .iter()
        .map(|(urls, username, credential)| RTCIceServer {
            urls: urls.clone(),
            username: username.clone(),
            credential: credential.clone(),
        })
        .collect();
    let policy = if settings.relay_only { RTCIceTransportPolicy::Relay } else { RTCIceTransportPolicy::All };
    let config = RTCConfigurationBuilder::new()
        .with_ice_servers(ice_servers)
        .with_ice_transport_policy(policy)
        .build();
    let Some(runtime) = webrtc::runtime::default_runtime() else {
        return Ended::Retry(t("Device stream connection failed. Reconnecting…"));
    };
    let (news, heard) = async_channel::unbounded();
    let built = PeerConnectionBuilder::new()
        .with_configuration(config)
        .with_media_engine(engine)
        .with_interceptor_registry(registry)
        .with_handler(Arc::new(Handler(news)))
        .with_runtime(runtime)
        .with_udp_addrs(vec!["0.0.0.0:0", "[::]:0"])
        .build()
        .await;
    let peer = match built {
        Ok(peer) => Arc::new(peer),
        Err(error) => return failed(error),
    };
    let session = Session {
        peer: peer.clone(),
        close_url: webrtc_url(access, target, "close"),
        id: session_id(),
    };
    let init = RTCRtpTransceiverInit {
        direction: RTCRtpTransceiverDirection::Recvonly,
        streams: Vec::new(),
        send_encodings: Vec::new(),
    };
    if let Err(error) = peer.add_transceiver_from_kind(RtpCodecKind::Video, Some(init)).await {
        return failed(error);
    }
    let offer = match peer.create_offer(None).await {
        Ok(offer) => offer,
        Err(error) => return failed(error),
    };
    if let Err(error) = peer.set_local_description(offer).await {
        return failed(error);
    }
    let gathered = tokio::time::timeout(*gathering, async {
        while let Ok(news) = heard.recv().await {
            if matches!(news, News::Gathered) {
                return true;
            }
        }
        false
    })
    .await
    .unwrap_or(false);
    let sdp = peer.local_description().await.map(|d| d.sdp).unwrap_or_default();
    // Cloud simulators need a reflexive or relay candidate; an offer without one waits longer
    // next time, up to the bound, then goes as gathered.
    if !gathered && !has_remote_candidate(&sdp) && *gathering < GATHERING_MAX {
        *gathering = (*gathering * 2).min(GATHERING_MAX);
        return Ended::Retry(t("Device stream found no network candidates yet. Retrying…"));
    }
    let response = crate::client::server_http()
        .post(webrtc_url(access, target, "offer"))
        .json(&json!({"type": "offer", "sdp": sdp, "sessionId": session.id, "codec": "h264"}))
        .send()
        .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => return Ended::Retry(error.to_string()),
    };
    let status = response.status().as_u16();
    if matches!(status, 401 | 403) {
        return Ended::Unauthorized;
    }
    if !response.status().is_success() {
        return Ended::Retry(t_with(
            "Device stream offer failed ({status}). Retrying…",
            &[("status", &status.to_string())],
        ));
    }
    let answer: Value = response.json().await.unwrap_or_default();
    let answer = (answer.get("type").and_then(Value::as_str) == Some("answer"))
        .then(|| answer.get("sdp").and_then(Value::as_str).map(str::to_owned))
        .flatten()
        .and_then(|sdp| RTCSessionDescription::answer(sdp).ok());
    let Some(answer) = answer else {
        return Ended::Retry(t("Device stream returned an invalid answer. Retrying…"));
    };
    if let Err(error) = peer.set_remote_description(answer).await {
        return failed(error);
    }
    let track = loop {
        match heard.recv().await {
            Ok(News::Track(track)) => break track,
            Ok(News::Failed) | Err(_) => return Ended::Retry(t("Device stream connection failed. Reconnecting…")),
            Ok(News::Gathered) => {}
        }
    };
    *gathering = GATHERING;
    let ended = receive(&track, &heard, decoded, rotation, make_decoder).await;
    drop(session);
    ended
}

fn has_remote_candidate(sdp: &str) -> bool {
    sdp.lines()
        .filter(|line| line.starts_with("a=candidate:"))
        .any(|line| line.contains(" typ srflx") || line.contains(" typ relay"))
}

/// The track's RTP into the decoder until the connection fails or the feed stalls.
async fn receive(
    track: &Arc<dyn TrackRemote>,
    heard: &async_channel::Receiver<News>,
    decoded: &Arc<Sink>,
    rotation: &(dyn Fn() -> i32 + Send + Sync),
    make_decoder: &MakeDecoder,
) -> Ended {
    let media_ssrc = track.ssrcs().await.first().copied().unwrap_or(0);
    let mut assembler = Assembler::default();
    let mut decoder: Option<Box<dyn Decoder>> = None;
    let mut asked: Option<Instant> = None;
    let mut last_frame: Option<Instant> = None;
    let request_keyframe = |asked: &mut Option<Instant>| {
        if asked.is_some_and(|at| at.elapsed() < KEYFRAME_REQUEST) {
            return None;
        }
        *asked = Some(Instant::now());
        Some(track.write_rtcp(vec![Box::new(PictureLossIndication { sender_ssrc: 0, media_ssrc })]))
    };
    loop {
        // After the first frame nothing else bounds a feed that stops.
        let wait = last_frame.map_or(Duration::MAX, |at| STALL.saturating_sub(at.elapsed()));
        let event = tokio::select! {
            event = track.poll() => event,
            news = heard.recv() => match news {
                Ok(News::Failed) | Err(_) => return Ended::Retry(t("Device stream connection failed. Reconnecting…")),
                Ok(_) => continue,
            },
            () = tokio::time::sleep(wait) => return Ended::Retry(t("Device stream stalled. Reconnecting…")),
        };
        let Some(event) = event else {
            return Ended::Retry(t("Device stream connection failed. Reconnecting…"));
        };
        let TrackRemoteEvent::OnRtpPacket(packet) = event else { continue };
        let header = &packet.header;
        for assembled in assembler.push(header.sequence_number, header.timestamp, header.marker, &packet.payload) {
            let (unit, key) = match assembled {
                Assembled::Unit(unit, key) => (unit, key),
                Assembled::Lost => {
                    decoder = None;
                    if let Some(request) = request_keyframe(&mut asked) {
                        let _ = request.await;
                    }
                    continue;
                }
            };
            if decoder.is_none() {
                if !key {
                    if let Some(request) = request_keyframe(&mut asked) {
                        let _ = request.await;
                    }
                    continue;
                }
                match make_decoder(decoded.clone()) {
                    Ok(created) => decoder = Some(created),
                    Err(error) => return Ended::Retry(error),
                }
            }
            let Some(active) = decoder.as_mut() else { continue };
            active.set_rotation(rotation());
            if active.decode(&unit, key).is_err() {
                decoder = None;
                continue;
            }
            last_frame = Some(Instant::now());
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_read_the_hub_s_transport_and_ice_servers() {
        let api = json!({"streamSettings": {"transport": "webrtc", "iceTransportPolicy": "relay",
            "iceServers": [{"urls": "turn:t.example:3478", "username": "u", "credential": "c"}, {"urls": ["stun:a", "stun:b"]}]}});
        let (webrtc, settings) = parse_settings(&api).unwrap();
        assert!(webrtc);
        assert!(settings.relay_only);
        assert_eq!(settings.ice_servers[0], (vec!["turn:t.example:3478".into()], "u".into(), "c".into()));
        assert_eq!(settings.ice_servers[1].0, vec!["stun:a".to_owned(), "stun:b".to_owned()]);
        let (webrtc, settings) = parse_settings(&json!({"stream": {"transport": "http"}})).unwrap();
        assert!(!webrtc);
        assert_eq!(settings, Settings::default());
        assert!(parse_settings(&json!({"stream": {"iceTransportPolicy": "none"}})).is_none());
        assert!(parse_settings(&json!({})).is_none());
    }

    #[test]
    fn rtp_reassembles_into_access_units() {
        let mut assembler = Assembler::default();
        let bytes = |data: &[u8]| bytes::Bytes::copy_from_slice(data);
        // SPS and PPS in one STAP-A, then an IDR slice in two FU-A fragments.
        let stap = [24, 0, 3, 0x67, 1, 2, 0, 2, 0x68, 3];
        assert!(assembler.push(1, 90, false, &bytes(&stap)).is_empty());
        assert!(assembler.push(2, 90, false, &bytes(&[0x7c, 0x85, 9, 9])).is_empty());
        let out = assembler.push(3, 90, true, &bytes(&[0x7c, 0x45, 8]));
        assert_eq!(
            out,
            vec![Assembled::Unit(vec![0, 0, 0, 1, 0x67, 1, 2, 0, 0, 0, 1, 0x68, 3, 0, 0, 0, 1, 0x65, 9, 9, 8], true)]
        );
        // A delta slice whose marker never came ends when the next timestamp starts.
        assert!(assembler.push(4, 180, false, &bytes(&[0x41, 7, 7])).is_empty());
        let out = assembler.push(5, 270, true, &bytes(&[0x41, 6, 6]));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0], Assembled::Unit(vec![0, 0, 0, 1, 0x41, 7, 7], false));
        // A gap in the sequence loses the unit it falls in.
        assert_eq!(assembler.push(9, 360, true, &bytes(&[0x41, 5, 5])), vec![Assembled::Lost]);
        assert_eq!(
            assembler.push(10, 450, true, &bytes(&[0x41, 4, 4])),
            vec![Assembled::Unit(vec![0, 0, 0, 1, 0x41, 4, 4], false)]
        );
    }

    /// The answering side of a serve-emu stand-in: a peer that sends one H.264 keyframe after
    /// another once connected, as serve-emu's WebRTC transport would.
    struct Answerer {
        gathered: async_channel::Sender<()>,
        connected: async_channel::Sender<()>,
    }

    #[async_trait]
    impl PeerConnectionEventHandler for Answerer {
        async fn on_ice_gathering_state_change(&self, state: RTCIceGatheringState) {
            if state == RTCIceGatheringState::Complete {
                let _ = self.gathered.try_send(());
            }
        }

        async fn on_connection_state_change(&self, state: RTCPeerConnectionState) {
            if state == RTCPeerConnectionState::Connected {
                let _ = self.connected.try_send(());
            }
        }
    }

    async fn fake_hub(listener: tokio::net::TcpListener, offers: async_channel::Sender<(String, tokio::sync::oneshot::Sender<String>)>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        while let Ok((mut stream, _)) = listener.accept().await {
            let offers = offers.clone();
            tokio::spawn(async move {
                let mut request = Vec::new();
                let mut buffer = [0u8; 8192];
                let (head, length) = loop {
                    let Ok(read) = stream.read(&mut buffer).await else { return };
                    if read == 0 {
                        return;
                    }
                    request.extend_from_slice(&buffer[..read]);
                    if let Some(end) = request.windows(4).position(|w| w == b"\r\n\r\n") {
                        let head = String::from_utf8_lossy(&request[..end]).to_string();
                        let length = head
                            .lines()
                            .find_map(|line| line.to_ascii_lowercase().strip_prefix("content-length:").map(|v| v.trim().parse::<usize>().unwrap_or(0)))
                            .unwrap_or(0);
                        request.drain(..end + 4);
                        break (head, length);
                    }
                };
                while request.len() < length {
                    let Ok(read) = stream.read(&mut buffer).await else { return };
                    if read == 0 {
                        return;
                    }
                    request.extend_from_slice(&buffer[..read]);
                }
                let body = if head.contains("/webrtc/offer") {
                    let offer: Value = serde_json::from_slice(&request).unwrap_or_default();
                    assert_eq!(offer["codec"], "h264");
                    let (reply, answer) = tokio::sync::oneshot::channel();
                    let _ = offers.send((offer["sdp"].as_str().unwrap_or("").to_owned(), reply)).await;
                    json!({"type": "answer", "sdp": answer.await.unwrap_or_default()}).to_string()
                } else {
                    "{}".to_owned()
                };
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    }

    #[test]
    fn a_webrtc_feed_brings_access_units_to_the_decoder() {
        use webrtc::media_stream::track_local::TrackLocal;
        use webrtc::media_stream::track_local::static_rtp::TrackLocalStaticRTP;
        struct Recorder(async_channel::Sender<(Vec<u8>, bool)>, Arc<Sink>);
        impl Decoder for Recorder {
            fn decode(&mut self, unit: &[u8], key: bool) -> Result<(), String> {
                let _ = self.0.try_send((unit.to_vec(), key));
                if let Some(frame) = super::super::Frame::bgra(1, 1, vec![0, 0, 0, 255]) {
                    self.1.frame(frame);
                }
                Ok(())
            }
        }
        let runtime = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        runtime.block_on(async {
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin = format!("http://{}", listener.local_addr().unwrap());
            let (offers, offered) = async_channel::unbounded();
            tokio::spawn(fake_hub(listener, offers));
            let codec = RTCRtpCodec {
                mime_type: "video/H264".into(),
                clock_rate: 90000,
                channels: 0,
                sdp_fmtp_line: "level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=42e01f".into(),
                rtcp_feedback: Vec::new(),
            };
            let answering = tokio::spawn(async move {
                let (offer, reply) = offered.recv().await.unwrap();
                let mut engine = MediaEngine::default();
                engine
                    .register_codec(RTCRtpCodecParameters { rtp_codec: codec.clone(), payload_type: 106 }, RtpCodecKind::Video)
                    .unwrap();
                let registry = register_default_interceptors(Registry::new(), &mut engine).unwrap();
                let (gathered, on_gathered) = async_channel::bounded(1);
                let (connected, on_connected) = async_channel::bounded(1);
                let peer = PeerConnectionBuilder::new()
                    .with_configuration(RTCConfigurationBuilder::new().build())
                    .with_media_engine(engine)
                    .with_interceptor_registry(registry)
                    .with_handler(Arc::new(Answerer { gathered, connected }))
                    .with_runtime(webrtc::runtime::default_runtime().unwrap())
                    .with_udp_addrs(vec!["0.0.0.0:0"])
                    .build()
                    .await
                    .unwrap();
                let ssrc = 4242;
                let track = Arc::new(TrackLocalStaticRTP::new(rtc::media_stream::MediaStreamTrack::new(
                    "stream".into(),
                    "video".into(),
                    "video".into(),
                    RtpCodecKind::Video,
                    vec![rtc::rtp_transceiver::rtp_sender::RTCRtpEncodingParameters {
                        rtp_coding_parameters: rtc::rtp_transceiver::rtp_sender::RTCRtpCodingParameters {
                            ssrc: Some(ssrc),
                            ..Default::default()
                        },
                        codec,
                        ..Default::default()
                    }],
                )));
                peer.add_track(track.clone() as Arc<dyn TrackLocal>).await.unwrap();
                peer.set_remote_description(RTCSessionDescription::offer(offer).unwrap()).await.unwrap();
                let answer = peer.create_answer(None).await.unwrap();
                peer.set_local_description(answer).await.unwrap();
                let _ = tokio::time::timeout(Duration::from_secs(3), on_gathered.recv()).await;
                let _ = reply.send(peer.local_description().await.unwrap().sdp);
                on_connected.recv().await.unwrap();
                // SPS and PPS in a STAP-A, then the IDR slice, again and again.
                let payloads: [&[u8]; 2] = [&[24, 0, 3, 0x67, 0x42, 0x1f, 0, 2, 0x68, 0xce], &[0x65, 0x88, 0x84]];
                for frame in 0u16..200 {
                    for (index, payload) in payloads.iter().enumerate() {
                        let packet = rtc::rtp::Packet {
                            header: rtc::rtp::Header {
                                version: 2,
                                marker: index == 1,
                                payload_type: 106,
                                sequence_number: frame * 2 + index as u16,
                                timestamp: frame as u32 * 3000,
                                ssrc,
                                ..Default::default()
                            },
                            payload: bytes::Bytes::copy_from_slice(payload),
                        };
                        let _ = track.write_rtp(packet).await;
                    }
                    tokio::time::sleep(Duration::from_millis(33)).await;
                }
                drop(peer);
            });
            let access = super::super::device_stream::Access::new(&origin, "ticket", "local");
            let target = Target { platform: "android".into(), device_id: "phone".into(), host_id: "local".into(), serve_sim_only: false };
            let (units, received) = async_channel::unbounded();
            let make = move |sink: Arc<Sink>| -> Result<Box<dyn Decoder>, String> { Ok(Box::new(Recorder(units.clone(), sink))) };
            let (sink, woken) = Sink::new();
            let feed = tokio::spawn(async move {
                let mut gathering = GATHERING;
                read(&access, &target, &Settings::default(), &sink, &|| 0, &make, &mut gathering).await;
            });
            let (unit, key) = tokio::time::timeout(Duration::from_secs(20), received.recv()).await.expect("an access unit").unwrap();
            assert!(key);
            assert_eq!(unit, [0, 0, 0, 1, 0x67, 0x42, 0x1f, 0, 0, 0, 1, 0x68, 0xce, 0, 0, 0, 1, 0x65, 0x88, 0x84]);
            assert!(woken.recv().await.is_ok());
            feed.abort();
            answering.abort();
        });
    }

    #[test]
    fn offers_count_reflexive_and_relay_candidates() {
        assert!(!has_remote_candidate("a=candidate:1 1 udp 1 10.0.0.2 5000 typ host\r\n"));
        assert!(has_remote_candidate("a=candidate:2 1 udp 1 1.2.3.4 5000 typ srflx raddr 0.0.0.0 rport 0\r\n"));
    }
}
