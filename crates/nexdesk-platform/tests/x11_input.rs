//! Opt-in test for a dedicated Xvfb display and the repository X11 fixture.
#![cfg(target_os = "linux")]

use std::{
    io::{BufRead, BufReader},
    process::{Child, Command, Stdio},
    sync::mpsc,
    thread,
    time::{Duration, Instant},
};

use nexdesk_platform::{Input, InputLease, NativeInput, initialize};
use serde_json::Value;

struct Fixture(Child);

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
#[ignore = "requires a dedicated Xvfb display and the local X11 fixture executable"]
fn receives_and_releases_real_x11_input() -> Result<(), Box<dyn std::error::Error>> {
    let display = std::env::var("DISPLAY")?;
    assert!(
        display
            .strip_prefix(':')
            .and_then(|value| value.parse::<u16>().ok())
            .is_some_and(|value| value >= 90)
    );
    assert!(std::env::var_os("WAYLAND_DISPLAY").is_none());
    let path = std::path::PathBuf::from(
        std::env::var_os("NEXDESK_X11_FIXTURE").ok_or("X11 fixture path missing")?,
    );
    assert!(
        path.is_absolute()
            && path
                .file_name()
                .is_some_and(|file| file == "x11-input-fixture")
    );
    let mut fixture = Fixture(Command::new(path).stdout(Stdio::piped()).spawn()?);
    let output = fixture
        .0
        .stdout
        .take()
        .ok_or("fixture events unavailable")?;
    let (send, receive) = mpsc::channel();
    let reader = thread::spawn(move || {
        for line in BufReader::new(output).lines().map_while(Result::ok) {
            if let Ok(event) = serde_json::from_str::<Value>(&line)
                && send.send(event).is_err()
            {
                break;
            }
        }
    });
    let ready = receive.recv_timeout(Duration::from_secs(3))?;
    assert_eq!(ready["event"], "fixture_ready");
    initialize();
    let mut input = InputLease::new(NativeInput::open()?);
    input.send(Input::Move { x: 160, y: 120 })?;
    input.send(Input::Key {
        usage: 0x0007_00e0,
        down: true,
    })?;
    input.send(Input::Button {
        button: 1,
        down: true,
    })?;
    input.release();

    let mut events = Vec::new();
    let deadline = Instant::now() + Duration::from_secs(3);
    while let Ok(event) = receive.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
        events.push(event);
        if events.len() == 4 {
            break;
        }
    }
    drop(fixture);
    assert!(reader.join().is_ok());
    assert_eq!(events.len(), 4);
    assert_eq!(
        (
            events[0]["event"].as_str(),
            events[0]["code"].as_u64(),
            events[0]["down"].as_u64()
        ),
        (Some("key"), Some(37), Some(1))
    );
    assert_eq!(
        (
            events[1]["event"].as_str(),
            events[1]["x"].as_u64(),
            events[1]["y"].as_u64()
        ),
        (Some("button"), Some(160), Some(120))
    );
    assert_eq!(
        (events[2]["event"].as_str(), events[2]["down"].as_u64()),
        (Some("button"), Some(0))
    );
    assert_eq!(
        (events[3]["event"].as_str(), events[3]["down"].as_u64()),
        (Some("key"), Some(0))
    );
    Ok(())
}
