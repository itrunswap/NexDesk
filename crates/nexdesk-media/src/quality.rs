#[cfg(feature = "webrtc")]
use libwebrtc::{rtp_parameters::DegradationPreference, rtp_sender::RtpSender};
use serde::{Deserialize, Serialize};

#[cfg(feature = "webrtc")]
use crate::MediaError;

#[cfg(any(feature = "webrtc", test))]
pub(crate) fn start_bitrate(relayed: bool) -> u64 {
    if relayed { 5_000_000 } else { 12_000_000 }
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Preset {
    #[default]
    Auto,
    Clear,
    Smooth,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
#[repr(u8)]
pub enum ResolutionLimit {
    Hd = 1,
    FullHd = 2,
    Qhd = 3,
    Uhd = 4,
}

impl ResolutionLimit {
    pub fn from_value(value: u8) -> Option<Self> {
        match value {
            1 => Some(Self::Hd),
            2 => Some(Self::FullHd),
            3 => Some(Self::Qhd),
            4 => Some(Self::Uhd),
            _ => None,
        }
    }

    pub fn size(self) -> FrameSize {
        let (width, height) = match self {
            Self::Hd => (1280, 720),
            Self::FullHd => (1920, 1080),
            Self::Qhd => (2560, 1440),
            Self::Uhd => (3840, 2160),
        };
        FrameSize { width, height }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct FrameSize {
    pub width: u32,
    pub height: u32,
}

impl FrameSize {
    pub(crate) fn fit(self, bounds: Self) -> Self {
        let Self { width, height } = self;
        let (max_width, max_height) = if height > width {
            (bounds.height, bounds.width)
        } else {
            (bounds.width, bounds.height)
        };
        if width <= max_width && height <= max_height {
            return self;
        }
        let (width, height) = if width * max_height > height * max_width {
            (max_width, height * max_width / width)
        } else {
            (width * max_height / height, max_height)
        };
        Self {
            width: (width & !1).max(2),
            height: (height & !1).max(2),
        }
    }
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct Quality {
    pub preset: Preset,
    pub fps: u16,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub resolution: Option<ResolutionLimit>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_mbps: Option<u16>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fixed_fps: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub low_latency: bool,
    /// If unset, only the Smooth preset opts out of true color.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chroma_444: Option<bool>,
}

impl Quality {
    pub const MAX_FPS: u16 = 240;

    pub fn new(preset: Preset, fps: u16) -> Self {
        Self {
            preset,
            fps,
            resolution: None,
            max_mbps: None,
            fixed_fps: false,
            low_latency: false,
            chroma_444: None,
        }
    }

    pub fn wants_chroma_444(self) -> bool {
        self.chroma_444.unwrap_or(self.preset != Preset::Smooth)
    }

    pub fn valid(self) -> bool {
        (self.fps == 0 || (10..=Self::MAX_FPS).contains(&self.fps))
            && self.max_mbps.is_none_or(|rate| (1..=80).contains(&rate))
    }

    pub(crate) fn at_capture_limit(self, limit: u16) -> Self {
        let limit = limit.clamp(10, Self::MAX_FPS);
        Self {
            fps: if self.fps == 0 {
                limit
            } else {
                self.fps.min(limit)
            },
            ..self
        }
    }

    pub fn bitrate_limit_for(self, source: Option<FrameSize>) -> Option<u64> {
        if let Some(mbps) = self.max_mbps {
            return Some(u64::from(mbps) * 1_000_000);
        }
        let bounds = self.resolution.map(ResolutionLimit::size);
        let output = match (source, bounds) {
            (Some(size), Some(cap)) => size.fit(cap),
            (Some(size), None) => size,
            (None, Some(cap)) => cap,
            (None, None) => ResolutionLimit::Uhd.size(),
        };
        let pixels = u64::from(output.width) * u64::from(output.height);
        let (smooth, clear) = match pixels {
            ..=921_600 => (6, 8),
            921_601..=2_073_600 => (10, 16),
            2_073_601..=3_686_400 => (16, 24),
            _ => (32, 48),
        };
        let base_mbps = if self.preset != Preset::Smooth {
            clear
        } else {
            smooth
        };
        // 30 FPS uses the tier's base. More frames share prediction work; at
        // low FPS reserve enough bits per update for fine edges and text.
        Some((base_mbps * 1_000_000 * (30 + u64::from(self.fps)) / 60).min(80_000_000))
    }

    #[cfg(feature = "webrtc")]
    pub(crate) fn apply(self, sender: &RtpSender, bitrate: Option<u64>) -> Result<(), MediaError> {
        if !self.valid() {
            return Err(MediaError::InvalidFrame);
        }
        let degradation = match self.preset {
            Preset::Auto | Preset::Clear => DegradationPreference::MaintainResolution,
            Preset::Smooth => DegradationPreference::MaintainFramerate,
        };
        // libwebrtc 0.4.2 exposes max_bitrate and degradation preference on the sender.
        // A peer-wide BWE floor would also force bandwidth on congested audio/data paths.
        let mut params = sender.parameters();
        if params.encodings.is_empty() {
            return Err(MediaError::WebRtc);
        }
        for encoding in &mut params.encodings {
            encoding.max_bitrate = bitrate;
            encoding.max_framerate = Some(f64::from(self.fps));
        }
        params.set_degradation_preference(degradation);
        sender.set_parameters(params)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn true_color_defaults_to_the_preset_and_preserves_an_explicit_choice() {
        assert!(Quality::new(Preset::Auto, 60).wants_chroma_444());
        let mut smooth = Quality::new(Preset::Smooth, 60);
        assert!(!smooth.wants_chroma_444());
        smooth.chroma_444 = Some(true);
        assert!(smooth.at_capture_limit(30).wants_chroma_444());
        let off: Quality =
            serde_json::from_str(r#"{"preset":"clear","fps":60,"chroma_444":false}"#).unwrap();
        assert!(!off.wants_chroma_444());
        assert_eq!(off.chroma_444, Some(false));
    }

    #[test]
    fn quality_flags_are_optional_and_preserved_by_refresh_limits() -> Result<(), serde_json::Error>
    {
        let legacy = r#"{"preset":"auto","fps":240}"#;
        let quality: Quality = serde_json::from_str(legacy)?;
        assert_eq!(quality, Quality::new(Preset::Auto, 240));
        assert_eq!(serde_json::to_string(&quality)?, legacy);
        let enabled: Quality = serde_json::from_str(
            r#"{"preset":"auto","fps":240,"fixed_fps":true,"low_latency":true}"#,
        )?;
        let limited = enabled.at_capture_limit(144);
        assert!(limited.fixed_fps && limited.low_latency);
        assert_eq!(limited.fps, 144);
        assert_eq!(
            serde_json::from_str::<Quality>(&serde_json::to_string(&limited)?)?,
            limited
        );
        Ok(())
    }

    #[test]
    fn desktop_tiers_respect_pixel_limits_and_explicit_bandwidth() {
        assert_eq!(start_bitrate(false), 12_000_000);
        assert_eq!(start_bitrate(true), 5_000_000);
        let source = ResolutionLimit::Uhd.size();
        for (preset, resolution, max_mbps, width) in [
            (Preset::Smooth, Some(ResolutionLimit::FullHd), 6, 1920),
            (Preset::Auto, Some(ResolutionLimit::FullHd), 12, 1920),
            (Preset::Clear, Some(ResolutionLimit::Qhd), 24, 2560),
            (Preset::Clear, None, 48, 3840),
        ] {
            let quality = Quality {
                resolution,
                max_mbps: Some(max_mbps),
                ..Quality::new(preset, 60)
            };
            let capture = crate::capture::CaptureSettings::new(60);
            capture.set(quality);
            assert_eq!(capture.output_size(source).width, width);
            assert_eq!(
                quality.bitrate_limit_for(Some(source)),
                Some(u64::from(max_mbps) * 1_000_000)
            );
        }
    }

    #[test]
    fn resolution_cap_preserves_orientation_and_never_upscales() {
        let fhd = ResolutionLimit::FullHd.size();
        let qhd = ResolutionLimit::Qhd.size();
        let uhd = ResolutionLimit::Uhd.size();
        assert_eq!(uhd.fit(qhd), qhd);
        assert_eq!(fhd.fit(uhd), fhd);
        assert_eq!(
            FrameSize {
                width: 2160,
                height: 3840
            }
            .fit(qhd),
            FrameSize {
                width: 1440,
                height: 2560
            }
        );
        assert_eq!(
            FrameSize {
                width: 3440,
                height: 1440
            }
            .fit(qhd),
            FrameSize {
                width: 2560,
                height: 1070
            }
        );
    }

    #[test]
    fn rate_follows_transmitted_pixels_and_user_caps() {
        let clear = Quality::new(Preset::Clear, 30);
        let fhd = ResolutionLimit::FullHd.size();
        let uhd = ResolutionLimit::Uhd.size();
        assert_eq!(clear.bitrate_limit_for(Some(uhd)), Some(48_000_000));
        assert_eq!(clear.bitrate_limit_for(Some(fhd)), Some(16_000_000));
        let qhd = Quality {
            resolution: Some(ResolutionLimit::Qhd),
            ..clear
        };
        assert_eq!(qhd.bitrate_limit_for(Some(uhd)), Some(24_000_000));
        assert_eq!(qhd.bitrate_limit_for(Some(fhd)), Some(16_000_000));
        assert_eq!(
            Quality::new(Preset::Smooth, 60).bitrate_limit_for(Some(uhd)),
            Some(48_000_000)
        );
        assert_eq!(
            Quality::new(Preset::Auto, 30).bitrate_limit_for(Some(uhd)),
            Some(48_000_000)
        );
        assert_eq!(
            Quality {
                max_mbps: Some(8),
                ..clear
            }
            .bitrate_limit_for(None),
            Some(8_000_000)
        );
        assert!(
            !Quality {
                max_mbps: Some(81),
                ..clear
            }
            .valid()
        );
    }

    #[test]
    fn automatic_and_high_refresh_use_the_capture_limit() {
        let auto = Quality::new(Preset::Auto, 0);
        assert!(auto.valid());
        assert_eq!(auto.at_capture_limit(144).fps, 144);
        assert_eq!(
            Quality::new(Preset::Clear, 240).at_capture_limit(120).fps,
            120
        );
        assert!(!Quality::new(Preset::Clear, 241).valid());
        assert_eq!(
            Quality::new(Preset::Clear, 240).bitrate_limit_for(None),
            Some(80_000_000)
        );
    }
}
