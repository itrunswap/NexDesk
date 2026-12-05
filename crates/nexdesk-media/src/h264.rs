//! H.264 payload negotiation for the native WebRTC bridge.

#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
#[repr(u32)]
pub(crate) enum Profile {
    #[default]
    Baseline = 66,
    Main = 77,
    High = 100,
}

#[cfg(feature = "webrtc")]
pub(crate) const MAIN: &str = "4d00";
#[cfg(feature = "webrtc")]
pub(crate) const HIGH: &str = "6400";
#[cfg(feature = "webrtc")]
const HIGH_444: &str = "f400";

#[cfg(feature = "webrtc")]
fn parameters(fmtp: &str) -> impl Iterator<Item = (&str, &str)> {
    fmtp.split(';')
        .filter_map(|part| part.trim().split_once('='))
}

#[cfg(feature = "webrtc")]
pub(crate) fn matches_profile(fmtp: &str, profile: &str) -> bool {
    let mut level = None;
    let mut mode = None;
    for (key, value) in parameters(fmtp) {
        match key {
            "profile-level-id" if level.replace(value).is_none() => {}
            "packetization-mode" if mode.replace(value).is_none() => {}
            "profile-level-id" | "packetization-mode" => return false,
            _ => {}
        }
    }
    mode == Some("1")
        && level.is_some_and(|value: &str| {
            value.len() == 6
                && value.is_ascii()
                && value.bytes().all(|byte| byte.is_ascii_hexdigit())
                && value[..4].eq_ignore_ascii_case(profile)
        })
}

#[cfg(feature = "webrtc")]
pub(crate) fn payload(sdp: &str, profile: &str) -> Option<u8> {
    let mut lines = sdp.lines().skip_while(|line| !line.starts_with("m=video "));
    let media = lines.next()?;
    let lines: Vec<_> = lines.take_while(|line| !line.starts_with("m=")).collect();
    media.split_ascii_whitespace().skip(3).find_map(|pt| {
        let payload = pt.parse::<u8>().ok().filter(|pt| *pt <= 127)?;
        let format = lines.iter().find_map(|line| {
            let (mapped, name) = line.strip_prefix("a=rtpmap:")?.split_once(' ')?;
            (mapped == pt).then_some(name)
        })?;
        if !format.eq_ignore_ascii_case("H264/90000") {
            return None;
        }
        lines.iter().find_map(|line| {
            let (mapped, fmtp) = line.strip_prefix("a=fmtp:")?.split_once(' ')?;
            (mapped == pt && matches_profile(fmtp, profile)).then_some(payload)
        })
    })
}

#[cfg(feature = "webrtc")]
pub(crate) fn rewrite_profile(sdp: &str, pt: u8, from: &str, to: &str) -> String {
    let prefix = format!("a=fmtp:{pt} ");
    let mut result = String::with_capacity(sdp.len());
    let mut video = false;
    for line in sdp.lines() {
        if line.starts_with("m=") {
            video = line.starts_with("m=video ");
        }
        if video
            && let Some(fmtp) = line.strip_prefix(&prefix)
            && matches_profile(fmtp, from)
        {
            result.push_str(&prefix);
            for (index, part) in fmtp.split(';').enumerate() {
                if index > 0 {
                    result.push(';');
                }
                if let Some(value) = part.trim().strip_prefix("profile-level-id=") {
                    result.push_str("profile-level-id=");
                    result.push_str(to);
                    result.push_str(&value[4..]);
                } else {
                    result.push_str(part);
                }
            }
        } else {
            result.push_str(line);
        }
        result.push_str("\r\n");
    }
    result
}

/// The pinned decoder factory advertises High 4:4:4, which decodes ordinary
/// High in 4:2:0. Use that receive-only payload for High on the wire, and leave
/// Baseline and Main available to existing hosts. The decoder still consumes
/// the actual SPS and PPS in the bitstream.
#[cfg(feature = "webrtc")]
pub(crate) fn offer_high(sdp: &str) -> Option<(u8, String)> {
    if payload(sdp, HIGH).is_some() {
        return None;
    }
    let pt = payload(sdp, HIGH_444)?;
    Some((pt, rewrite_profile(sdp, pt, HIGH_444, HIGH)))
}

#[cfg(feature = "webrtc")]
pub(crate) fn answer_to_decoder(sdp: &str, offered: Option<u8>) -> Option<String> {
    let pt = offered?;
    (payload(sdp, HIGH) == Some(pt)).then(|| rewrite_profile(sdp, pt, HIGH, HIGH_444))
}

#[cfg(feature = "webrtc")]
#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_high_offer_retains_legacy_payloads_and_restores_the_decoder_format() {
        let sdp = concat!(
            "v=0\r\n",
            "m=video 9 UDP/TLS/RTP/SAVPF 96 97 98 99\r\n",
            "a=rtpmap:96 H264/90000\r\n",
            "a=fmtp:96 packetization-mode=1;profile-level-id=42e01f\r\n",
            "a=rtpmap:97 H264/90000\r\n",
            "a=fmtp:97 packetization-mode=1;profile-level-id=4d001f\r\n",
            "a=rtpmap:98 H264/90000\r\n",
            "a=fmtp:98 level-asymmetry-allowed=1;packetization-mode=1;profile-level-id=f4001f\r\n",
            "a=rtpmap:99 rtx/90000\r\n",
            "a=fmtp:99 apt=98\r\n",
            "m=audio 9 UDP/TLS/RTP/SAVPF 98\r\n",
            "a=fmtp:98 packetization-mode=1;profile-level-id=f4001f\r\n",
        );
        let (pt, offer) = offer_high(sdp).unwrap();
        assert_eq!(pt, 98);
        assert_eq!(payload(&offer, HIGH), Some(98));
        assert_eq!(payload(&offer, MAIN), Some(97));
        assert_eq!(payload(&offer, "42e0"), Some(96));
        assert_eq!(answer_to_decoder(&offer, Some(pt)).as_deref(), Some(sdp));
        assert!(answer_to_decoder(sdp, Some(pt)).is_none());
        assert!(answer_to_decoder(&offer, Some(97)).is_none());
        assert!(offer_high(&offer).is_none());
    }
}
