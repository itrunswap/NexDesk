use std::{net::SocketAddr, time::Duration};

use nexdesk_core::{DeviceId, PAIRING_HEADER, SCOPED_PAIRING_VERSION};
use nexdesk_directory::{
    DirectoryClient, DirectoryError, IceConfiguration, PairStep, RemoteIdentity, ServerOrigin,
};
#[cfg(feature = "webrtc")]
use nexdesk_media::ControllerOffer;
use nexdesk_media::{Codec, DesktopView, IceOptions, IceServer, MediaError};
use serde::{Deserialize, Serialize, de::DeserializeOwned};
use tokio::task::JoinHandle;
use zeroize::Zeroizing;

use crate::{
    collaboration::Capabilities,
    control::Grant,
    controller::{ControllerKey, ControllerProof},
    native_ice::{NativeDiagnostics, PendingNative},
    pairing::{
        AccessCode, ClientConfirmation, ClientPairing, ConnectionSecret, HTTP_BODY_LIMIT,
        HostIdentity, LoginChallenge, LoginConfirmation, NativeSessionKey, PairingError,
        PairingScope, ProtectedAnswer, SignalKey,
    },
    transport::{NATIVE_DESCRIPTION, NativeFallbackReason, TransportCapabilities},
};

#[derive(Debug, thiserror::Error)]
pub enum SessionError {
    #[error("pairing rejected")]
    Rejected,
    #[error("the host declined the desktop request")]
    Declined,
    #[error("the host no longer permits this session to resume")]
    ResumeExpired,
    #[error("the host does not expose the desktop LAN protocol")]
    Unsupported,
    #[error("the controller did not confirm the host identity")]
    Unconfirmed,
    #[error("the host has reached its pairing or session limit")]
    Busy,
    #[error("unable to reach the LAN host")]
    Unreachable,
    #[error("the remote device is offline at this ID service")]
    DeviceOffline,
    #[error("the ID service or its signaling connection did not respond")]
    DirectoryUnavailable,
    #[error("this ID session requires an available TURN relay")]
    RelayUnavailable,
    #[error(
        "this ID service requires both devices to support authenticated TURN; update NexDesk on both devices"
    )]
    ProtocolUpgrade,
    #[error("the LAN host returned an invalid response")]
    InvalidResponse,
    #[error(transparent)]
    Pairing(#[from] PairingError),
    #[error(transparent)]
    Media(#[from] MediaError),
}

pub struct ConnectedViewer {
    pub identity: HostIdentity,
    pub view: DesktopView,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopOffer {
    pub sdp: String,
    pub request_input: bool,
    pub resume: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Capabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteIdentity>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub controller_proof: Option<ControllerProof>,
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DesktopAnswer {
    pub sdp: String,
    pub grant: Grant,
    pub resume: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub capabilities: Option<Capabilities>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub remote: Option<RemoteIdentity>,
}

pub struct ConnectedDesktop {
    pub connection: DesktopConnection,
    pub grant: Grant,
    pub resume: Zeroizing<String>,
    pub capabilities: Option<Capabilities>,
}

pub struct DesktopConnection {
    pub identity: HostIdentity,
    pub view: DesktopView,
    pub webrtc_fallback: bool,
    pub native_fallback_reason: Option<NativeFallbackReason>,
}

#[derive(Clone, Copy)]
pub struct DesktopRequest<'a> {
    pub input: bool,
    pub resume: Option<&'a str>,
    pub capabilities: Option<Capabilities>,
    pub controller: Option<&'a ControllerKey>,
    pub force_relay: bool,
    pub system_cursor: bool,
    pub allow_native: bool,
    pub start_chroma_444: bool,
    pub native_diagnostics: Option<&'a NativeDiagnostics>,
}

type NativeOffer = (PendingNative, NativeSessionKey);
type NativePreparation = Result<Option<NativeOffer>, NativeFallbackReason>;
#[cfg(feature = "webrtc")]
type RtcOffer = ControllerOffer;
#[cfg(not(feature = "webrtc"))]
type RtcOffer = ();

type NativeDecoderCapabilities = (Vec<Codec>, bool);

fn probe_native_decoder(allow_native: bool) -> Option<JoinHandle<NativeDecoderCapabilities>> {
    (cfg!(target_os = "windows") && allow_native)
        .then(|| tokio::spawn(nexdesk_media::native_decode_capabilities()))
}

async fn gather_native(
    decoder: Option<JoinHandle<NativeDecoderCapabilities>>,
    ice: IceOptions,
    loopback: bool,
    start_chroma_444: bool,
    diagnostics: Option<&NativeDiagnostics>,
) -> Result<Option<PendingNative>, NativeFallbackReason> {
    let Some(decoder) = decoder else {
        return Ok(None);
    };
    let (pending, codecs) = tokio::join!(
        PendingNative::gather_with_diagnostics(
            ice,
            loopback,
            diagnostics.cloned().unwrap_or_default()
        ),
        decoder,
    );
    let mut pending = pending?;
    let (codecs, chroma_444) = codecs.unwrap_or_else(|_| (vec![Codec::H264], false));
    pending.set_codecs(codecs);
    pending.candidates.chroma_444 = chroma_444;
    pending.candidates.disable_444_on_start = chroma_444 && !start_chroma_444;
    Ok(Some(pending))
}

async fn native_offer(
    pending: Result<Option<PendingNative>, NativeFallbackReason>,
    key: Option<NativeSessionKey>,
) -> NativePreparation {
    let Some(pending) = pending? else {
        return Ok(None);
    };
    if let Some(key) = key {
        return Ok(Some((pending, key)));
    }
    let reason = NativeFallbackReason::RemoteUnsupported;
    pending
        .diagnostics()
        .fail(reason.code(), reason.to_string());
    pending.close().await;
    Err(reason)
}

async fn prepare_rtc(
    _route: Option<(IceOptions, bool)>,
    _options: DesktopRequest<'_>,
) -> Result<Option<RtcOffer>, MediaError> {
    #[cfg(feature = "webrtc")]
    {
        let rtc = match _route {
            Some((ice, shell)) => ControllerOffer::routed(ice, shell).await,
            None if _options.capabilities.is_some() => ControllerOffer::collaboration().await,
            None => ControllerOffer::desktop().await,
        }?;
        Ok(Some(rtc.with_system_cursor(_options.system_cursor)))
    }
    #[cfg(not(feature = "webrtc"))]
    Ok(None)
}

fn desktop_sdp(
    rtc: Option<&RtcOffer>,
    native: Option<&NativeOffer>,
    options: DesktopRequest<'_>,
) -> Result<Zeroizing<String>, SessionError> {
    if rtc.is_none() && native.is_none() {
        return Err(SessionError::Unsupported);
    }
    #[cfg(feature = "webrtc")]
    let mut sdp = Zeroizing::new(
        rtc.map_or(NATIVE_DESCRIPTION, ControllerOffer::sdp)
            .to_owned(),
    );
    #[cfg(not(feature = "webrtc"))]
    let mut sdp = Zeroizing::new(NATIVE_DESCRIPTION.to_owned());
    if rtc.is_none() {
        nexdesk_media::advertise_native_media(
            &mut sdp,
            options.system_cursor,
            options.capabilities.is_some(),
        );
    }
    if let Some((pending, _)) = native {
        TransportCapabilities::native_with_fallback(pending.candidates.clone(), rtc.is_some())
            .advertise(&mut sdp)
            .ok_or(SessionError::InvalidResponse)?;
    }
    Ok(sdp)
}

pub async fn connect_desktop<F: Future<Output = bool>>(
    address: SocketAddr,
    code: impl Into<ConnectionSecret>,
    trusted_host: Option<HostIdentity>,
    options: DesktopRequest<'_>,
    confirm_identity: impl FnOnce(HostIdentity) -> F,
    waiting_for_consent: impl FnOnce(),
) -> Result<ConnectedDesktop, SessionError> {
    let http = client()?;
    let base = format!("http://{address}");
    let capabilities = options.capabilities;
    let (path, scope) = if capabilities.is_some() {
        ("m3", PairingScope::Collaboration)
    } else {
        ("m2", PairingScope::Desktop)
    };
    let (client, request) = ClientPairing::start_in(code, scope)?;
    let decoder = probe_native_decoder(options.allow_native);
    let pair = async {
        let challenge = post(&http, &format!("{base}/{path}/pair/start"), &request, None).await?;
        let pairing = confirm_peer(client, challenge, trusted_host).await?;
        if !confirm_identity(pairing.identity).await {
            return Err(SessionError::Unconfirmed);
        }
        Ok(pairing)
    };
    // LAN preparation only binds local sockets and probes local codecs. The
    // media offer leaves this process after the host identity is confirmed.
    let prepare = async {
        let candidates = tokio::join!(
            prepare_rtc(None, options),
            gather_native(
                decoder,
                IceOptions::Lan,
                address.ip().is_loopback(),
                options.start_chroma_444,
                options.native_diagnostics,
            ),
        );
        Ok(candidates)
    };
    let (pairing, (rtc, pending)) = tokio::try_join!(pair, prepare)?;
    let identity = pairing.identity;
    let native = native_offer(pending, pairing.native_session_key()).await;
    let candidates = native.as_ref().ok().and_then(Option::as_ref);
    let rtc = match rtc {
        Ok(rtc) => rtc,
        Err(_) if candidates.is_some() => None,
        Err(error) => return Err(error.into()),
    };
    let (proof, answer_key) = protect_desktop(
        &desktop_sdp(rtc.as_ref(), candidates, options)?,
        pairing,
        options,
        None,
    )?;
    waiting_for_consent();
    let response: ProtectedAnswer = post(
        &http,
        &format!("{base}/{path}/pair/finish"),
        &proof,
        Some(Duration::from_secs(40)),
    )
    .await?;
    finish_desktop(rtc, native, answer_key, response, identity, options, None).await
}

pub async fn connect_routed<F: Future<Output = bool>>(
    origin: ServerOrigin,
    device: DeviceId,
    code: impl Into<ConnectionSecret>,
    trusted_host: Option<HostIdentity>,
    options: DesktopRequest<'_>,
    confirm_identity: impl FnOnce(HostIdentity) -> F,
    waiting_for_consent: impl FnOnce(),
) -> Result<ConnectedDesktop, SessionError> {
    let directory = DirectoryClient::new(origin).map_err(directory_error)?;
    connect_via_directory(
        directory,
        device,
        code,
        trusted_host,
        options,
        confirm_identity,
        waiting_for_consent,
    )
    .await
}

pub async fn connect_via_directory<F: Future<Output = bool>>(
    directory: DirectoryClient,
    device: DeviceId,
    code: impl Into<ConnectionSecret>,
    trusted_host: Option<HostIdentity>,
    options: DesktopRequest<'_>,
    confirm_identity: impl FnOnce(HostIdentity) -> F,
    waiting_for_consent: impl FnOnce(),
) -> Result<ConnectedDesktop, SessionError> {
    let remote = RemoteIdentity::new(directory.origin(), &device);
    // Codec probing is local. Routed ICE still waits for authenticated TURN
    // credentials from the directory before contacting any server.
    let decoder = probe_native_decoder(options.allow_native);
    let route = directory.open(&device).await.map_err(directory_error)?;
    let (client, request) = ClientPairing::start_in(code, PairingScope::Directory)?;
    let challenge: LoginChallenge = directory
        .pair(&route, PairStep::Start, &request)
        .await
        .map_err(directory_error)?;
    if challenge.proof_version != route.pairing {
        return Err(SessionError::InvalidResponse);
    }
    let pairing = confirm_peer(client, challenge, trusted_host).await?;
    let identity = pairing.identity;
    if !confirm_identity(identity).await {
        return Err(SessionError::Unconfirmed);
    }
    let mut ice = if route.pairing.is_some() {
        directory
            .pair(&route, PairStep::Authenticate, pairing.proof())
            .await
            .map_err(directory_error)?
    } else {
        route.ice.clone()
    };
    ice.relay_only |= options.force_relay;
    if !ice.valid() {
        return Err(SessionError::RelayUnavailable);
    }
    let shell = options
        .capabilities
        .is_some_and(|bits| bits.includes(Capabilities::SHELL));
    let relay_only = ice.relay_only;
    let ice = ice_options(ice);
    // ServerOrigin only accepts cleartext HTTP for local development.
    let loopback = directory.origin().as_str().starts_with("http://");
    let (rtc, pending) = tokio::join!(
        prepare_rtc(Some((ice.clone(), shell)), options),
        gather_native(
            decoder,
            ice,
            loopback,
            options.start_chroma_444,
            options.native_diagnostics
        ),
    );
    let native = native_offer(pending, pairing.native_session_key()).await;
    let candidates = native.as_ref().ok().and_then(Option::as_ref);
    let rtc = match rtc {
        Ok(rtc) => rtc,
        Err(_) if candidates.is_some() => None,
        Err(MediaError::IceTimeout) if relay_only => return Err(SessionError::RelayUnavailable),
        Err(error) => return Err(error.into()),
    };
    if relay_only && rtc.is_none() && candidates.is_none() {
        return Err(SessionError::RelayUnavailable);
    }
    let options = DesktopRequest {
        capabilities: Some(options.capabilities.unwrap_or_default()),
        ..options
    };
    let (proof, answer_key) = protect_desktop(
        &desktop_sdp(rtc.as_ref(), candidates, options)?,
        pairing,
        options,
        Some(&remote),
    )?;
    waiting_for_consent();
    let response = if route.pairing.is_some() {
        directory
            .pair(&route, PairStep::Finish, &proof.split().1)
            .await
    } else {
        directory.pair(&route, PairStep::Finish, &proof).await
    }
    .map_err(directory_error)?;
    finish_desktop(
        rtc,
        native,
        answer_key,
        response,
        identity,
        options,
        Some(&remote),
    )
    .await
}

pub fn ice_options(ice: IceConfiguration) -> IceOptions {
    IceOptions::Routed {
        servers: ice
            .servers
            .into_iter()
            .map(|server| IceServer {
                urls: server.urls,
                username: server.username,
                password: server.credential,
            })
            .collect(),
        relay_only: ice.relay_only,
    }
}

fn directory_error(error: DirectoryError) -> SessionError {
    match error {
        DirectoryError::Offline => SessionError::DeviceOffline,
        DirectoryError::Unreachable | DirectoryError::Proxy => SessionError::DirectoryUnavailable,
        DirectoryError::Declined => SessionError::Declined,
        DirectoryError::Rejected => SessionError::Rejected,
        DirectoryError::Busy => SessionError::Busy,
        DirectoryError::Expired => SessionError::ResumeExpired,
        DirectoryError::UpgradeRequired => SessionError::ProtocolUpgrade,
        DirectoryError::Origin | DirectoryError::InvalidResponse => SessionError::InvalidResponse,
    }
}

async fn confirm_peer(
    client: ClientPairing,
    challenge: LoginChallenge,
    trusted_host: Option<HostIdentity>,
) -> Result<ClientConfirmation, SessionError> {
    tokio::task::spawn_blocking(move || client.authenticate(challenge, trusted_host))
        .await
        .map_err(|_| SessionError::Rejected)?
        .map_err(SessionError::from)
}

fn protect_desktop(
    sdp: &str,
    pairing: ClientConfirmation,
    options: DesktopRequest<'_>,
    remote: Option<&RemoteIdentity>,
) -> Result<(LoginConfirmation, SignalKey), SessionError> {
    let mut offer = DesktopOffer {
        sdp: sdp.to_owned(),
        request_input: options.input,
        resume: options.resume.map(str::to_owned),
        capabilities: options.capabilities,
        remote: remote.cloned(),
        controller_proof: None,
    };
    if let Some((controller, binding)) = options.controller.zip(pairing.binding()) {
        offer.controller_proof = Some(
            controller
                .prove(binding, &pairing.proof().id, &offer)
                .map_err(|_| PairingError::Rejected)?,
        );
    }
    let payload =
        Zeroizing::new(serde_json::to_string(&offer).map_err(|_| PairingError::InvalidSignal)?);
    Ok(pairing.seal(&payload)?)
}

async fn finish_desktop(
    _rtc: Option<RtcOffer>,
    native: NativePreparation,
    answer_key: SignalKey,
    response: ProtectedAnswer,
    identity: HostIdentity,
    options: DesktopRequest<'_>,
    remote: Option<&RemoteIdentity>,
) -> Result<ConnectedDesktop, SessionError> {
    let clear = Zeroizing::new(answer_key.open(&response.answer)?);
    let answer: DesktopAnswer =
        serde_json::from_str(&clear).map_err(|_| SessionError::InvalidResponse)?;
    if answer.resume.len() != 43
        || answer.remote.as_ref() != remote
        || (!options.input && answer.grant == Grant::Control)
        || match (options.capabilities, answer.capabilities) {
            (Some(requested), Some(grant)) => !requested.includes(grant),
            (None, None) => false,
            _ => true,
        }
    {
        return Err(SessionError::InvalidResponse);
    }
    let advertised = TransportCapabilities::from_sdp(&answer.sdp);
    let webrtc_fallback = _rtc.is_some()
        && advertised
            .as_ref()
            .is_none_or(TransportCapabilities::web_rtc);
    #[cfg(target_os = "windows")]
    let view = async {
        let Some((pending, key)) = native? else {
            return Ok(None);
        };
        let remote = match answer_native_candidates(advertised.as_ref()) {
            Ok(remote) => remote.clone(),
            Err(reason) => {
                pending
                    .diagnostics()
                    .fail(reason.code(), reason.to_string());
                pending.close().await;
                return Err(reason);
            }
        };
        let link = pending
            .connect(remote, key, crate::native_ice::Role::Controller)
            .await?;
        let shell = answer
            .capabilities
            .is_some_and(|grant| grant.includes(Capabilities::SHELL));
        match DesktopView::native(
            link.clone(),
            answer.capabilities.is_some(),
            shell,
            &answer.sdp,
        )
        .await
        {
            Ok(view) => Ok(Some(view)),
            Err(error) => {
                let reason = match error {
                    MediaError::VideoTimeout => NativeFallbackReason::FirstFrameTimeout,
                    _ => NativeFallbackReason::NativeStartupFailed,
                };
                link.diagnostics
                    .fail_if_empty(reason.code(), reason.to_string());
                link.close().await;
                Err(reason)
            }
        }
    }
    .await;
    #[cfg(not(target_os = "windows"))]
    let view = native.map(|_| None);
    let (view, native_fallback_reason) = match view {
        Ok(Some(view)) => {
            // Peer::drop closes libwebrtc, including its unused TURN allocations.
            #[cfg(feature = "webrtc")]
            drop(_rtc);
            (view, None)
        }
        #[cfg(feature = "webrtc")]
        fallback if webrtc_fallback => {
            let rtc = _rtc.ok_or(MediaError::WebRtcDisabled)?;
            let view = DesktopView::WebRtc(Box::new(rtc.apply_answer(&answer.sdp).await?));
            (view, fallback.err())
        }
        _ => return Err(MediaError::NativeTransport.into()),
    };
    Ok(ConnectedDesktop {
        connection: DesktopConnection {
            identity,
            view,
            webrtc_fallback,
            native_fallback_reason,
        },
        grant: answer.grant,
        resume: Zeroizing::new(answer.resume),
        capabilities: answer.capabilities,
    })
}

#[cfg(any(target_os = "windows", test))]
fn answer_native_candidates(
    advertised: Option<&TransportCapabilities>,
) -> Result<&crate::transport::NativeCandidates, NativeFallbackReason> {
    let advertised = advertised.ok_or(NativeFallbackReason::RemoteUnsupported)?;
    advertised
        .native_candidates()
        .ok_or(if advertised.native_gather_failed {
            NativeFallbackReason::RemoteGatherFailed
        } else if advertised.native_transport.is_some() {
            NativeFallbackReason::NoRemoteCandidates
        } else {
            NativeFallbackReason::RemoteUnsupported
        })
}

#[cfg(feature = "webrtc")]
pub async fn connect(
    address: SocketAddr,
    code: AccessCode,
    trusted_host: Option<HostIdentity>,
) -> Result<ConnectedViewer, SessionError> {
    let http = client()?;
    let (client, request) = ClientPairing::start_in(code, PairingScope::Preview)?;
    let base = format!("http://{address}");
    let challenge: LoginChallenge =
        post(&http, &format!("{base}/m1/pair/start"), &request, None).await?;
    let offer = ControllerOffer::new().await?;
    let sdp = offer.sdp().to_owned();
    let (proof, answer_key, identity) =
        tokio::task::spawn_blocking(move || client.confirm(challenge, trusted_host, &sdp))
            .await
            .map_err(|_| SessionError::Rejected)??;
    let response: ProtectedAnswer =
        post(&http, &format!("{base}/m1/pair/finish"), &proof, None).await?;
    let answer = answer_key.open(&response.answer)?;
    let view = DesktopView::WebRtc(Box::new(offer.apply_answer(&answer).await?));
    Ok(ConnectedViewer { identity, view })
}

#[cfg(not(feature = "webrtc"))]
pub async fn connect(
    _address: SocketAddr,
    _code: AccessCode,
    _trusted_host: Option<HostIdentity>,
) -> Result<ConnectedViewer, SessionError> {
    Err(SessionError::Unsupported)
}

fn client() -> Result<reqwest::Client, SessionError> {
    reqwest::Client::builder()
        .no_proxy()
        .redirect(reqwest::redirect::Policy::none())
        .timeout(Duration::from_secs(12))
        .build()
        .map_err(|_| SessionError::Unreachable)
}

async fn post<In: Serialize, Out: DeserializeOwned>(
    http: &reqwest::Client,
    url: &str,
    body: &In,
    deadline: Option<Duration>,
) -> Result<Out, SessionError> {
    let mut request = http
        .post(url)
        .header(PAIRING_HEADER, SCOPED_PAIRING_VERSION.to_string())
        .json(body);
    if let Some(deadline) = deadline {
        request = request.timeout(deadline);
    }
    let mut response = request
        .send()
        .await
        .map_err(|_| SessionError::Unreachable)?;
    match response.status().as_u16() {
        200 => {}
        401 => return Err(SessionError::Rejected),
        403 => return Err(SessionError::Declined),
        404 => return Err(SessionError::Unsupported),
        410 => return Err(SessionError::ResumeExpired),
        429 | 503 => return Err(SessionError::Busy),
        _ => return Err(SessionError::InvalidResponse),
    }
    if response
        .content_length()
        .is_some_and(|length| length > HTTP_BODY_LIMIT as u64)
    {
        return Err(SessionError::InvalidResponse);
    }
    let mut bytes = Vec::new();
    while let Some(chunk) = response
        .chunk()
        .await
        .map_err(|_| SessionError::Unreachable)?
    {
        if chunk.len() > HTTP_BODY_LIMIT - bytes.len() {
            return Err(SessionError::InvalidResponse);
        }
        bytes.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&bytes).map_err(|_| SessionError::InvalidResponse)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pairing::HostPairing;

    #[test]
    fn distinguishes_missing_native_support_from_remote_gather_failure() {
        assert!(matches!(
            answer_native_candidates(None),
            Err(NativeFallbackReason::RemoteUnsupported)
        ));
        let fallback = TransportCapabilities::web_rtc_after_native_gather_failure();
        assert!(matches!(
            answer_native_candidates(Some(&fallback)),
            Err(NativeFallbackReason::RemoteGatherFailed)
        ));
    }

    #[test]
    fn desktop_offers_only_carry_the_controller_proof_after_negotiation()
    -> Result<(), Box<dyn std::error::Error>> {
        let code = b"T5kq8V";
        let host = HostPairing::enroll(&AccessCode::parse(code)?)?;
        let controller = ControllerKey::from_pkcs8(&ControllerKey::generate()?)?;
        let options = DesktopRequest {
            input: true,
            resume: None,
            capabilities: Some(Capabilities::default()),
            controller: Some(&controller),
            force_relay: false,
            system_cursor: false,
            allow_native: true,
            start_chroma_444: true,
            native_diagnostics: None,
        };
        for scope in [PairingScope::Legacy, PairingScope::Collaboration] {
            let (client, request) =
                ClientPairing::start_in(AccessCode::parse(code)?, PairingScope::Collaboration)?;
            let (pending, challenge) = host.start_in(request, scope)?;
            let paired = client.authenticate(challenge, Some(host.identity()))?;
            let (confirmation, _) = protect_desktop("test desktop offer", paired, options, None)?;
            let (proof, offer) = confirmation.split();
            let challenge = proof.id.clone();
            let authenticated = pending.authenticate(proof)?;
            let (payload, _, binding) = authenticated.open_bound(offer)?;
            let mut offer: DesktopOffer = serde_json::from_str(&payload)?;
            if scope == PairingScope::Legacy {
                assert!(offer.controller_proof.is_none());
                assert!(
                    serde_json::to_value(&offer)?
                        .get("controller_proof")
                        .is_none()
                );
            } else {
                let proof = offer.controller_proof.take().expect("negotiated proof");
                let binding = binding.expect("scoped session binding");
                assert!(proof.verify(&binding, &challenge, &offer)?.is_some());
            }
        }
        Ok(())
    }
}
