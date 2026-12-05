//! Opt-in platform tests using private Xvfb and PulseAudio services.
#![cfg(target_os = "linux")]

use std::{
    thread,
    time::{Duration, Instant},
};

use nexdesk_platform::{AUDIO_SAMPLES, AudioCapture, AudioOutput, Clipboard, Monitor};

#[test]
#[ignore = "requires an isolated Xvfb display numbered 90 or higher"]
fn x11_text_and_display_modes() -> Result<(), Box<dyn std::error::Error>> {
    let display = std::env::var("DISPLAY")?;
    assert!(
        display
            .strip_prefix(':')
            .and_then(|value| value.parse::<u16>().ok())
            .is_some_and(|value| value >= 90)
    );
    assert!(std::env::var_os("WAYLAND_DISPLAY").is_none());
    let mut writer = Clipboard::open()?;
    let mut reader = Clipboard::open()?;
    let text = "NexDesk 中文\n第二行 🙂";
    writer.write(text.to_owned())?;
    assert_eq!(reader.read()?, text);
    writer.write(String::new())?;
    assert_eq!(reader.read()?, "");

    let monitor = Monitor::locate(0, -1).ok_or("no active RandR output on the fixture")?;
    let current = monitor.current()?;
    assert_eq!((current.width, current.height), (800, 480));
    assert!(monitor.modes()?.contains(&current));
    assert_eq!(monitor.apply(current)?, current);
    Ok(())
}

#[test]
#[ignore = "requires a private PulseAudio null-sink fixture"]
fn system_monitor_receives_real_playout() -> Result<(), Box<dyn std::error::Error>> {
    let server = std::env::var("PULSE_SERVER")?;
    assert!(std::env::var("NEXDESK_PULSE_FIXTURE").as_deref() == Ok(&server));
    let socket = server
        .strip_prefix("unix:")
        .ok_or("expected an isolated Unix socket")?;
    assert!(socket.starts_with("/tmp/nexdesk-pulse-") && socket.ends_with("/pulse.sock"));
    let capture = AudioCapture::start()?;
    let output = AudioOutput::start(20)?;
    let deadline = Instant::now() + Duration::from_secs(7);
    let samples = vec![2000; AUDIO_SAMPLES];
    let mut audible = 0;
    while Instant::now() < deadline {
        output.submit(&samples);
        while let Some(frame) = capture.next() {
            if frame.iter().any(|&sample| sample.unsigned_abs() > 25) {
                audible += 1;
            }
        }
        if audible >= 15 {
            break;
        }
        thread::sleep(Duration::from_millis(10));
    }
    assert!(capture.status().available && output.status().available);
    assert!(capture.status().frames >= 15 && output.status().frames >= 15);
    assert!(audible >= 15);
    Ok(())
}
