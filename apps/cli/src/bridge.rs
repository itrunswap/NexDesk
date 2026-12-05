//! Versioned, bounded local stdio transport used by the Pi extension.

use std::{
    io::{self, BufRead, Read, Write},
    thread,
    time::Duration,
};

use nexdesk_session::{
    control::{Action, ActionKind},
    pairing::AccessCode,
};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio::sync::mpsc;
use zeroize::Zeroizing;

use crate::{
    Result, Target,
    desktop::{CommandResult, Live},
    render::{Layout, bridge_image},
};

const INPUT_LIMIT: u64 = 4096;
const VERSION: u16 = 1;

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Command {
    Start {
        version: u16,
        code: String,
        cols: u16,
        rows: u16,
    },
    Trust {
        accept: bool,
    },
    Size {
        cols: u16,
        rows: u16,
    },
    Local {
        text: String,
    },
    Keys {
        codes: Vec<u32>,
    },
    Pointer {
        col: u16,
        row: u16,
        button: u8,
        down: bool,
    },
    Release,
    Close,
}

pub(crate) async fn run(target: Target) -> Result<()> {
    let (send, mut commands) = mpsc::channel(32);
    thread::Builder::new()
        .name("nexdesk-bridge-input".into())
        .spawn(move || {
            let mut terminal = io::stdin().lock();
            let mut bytes = Zeroizing::new(Vec::with_capacity(INPUT_LIMIT as usize));
            while let Some(command) = read_command(&mut terminal, &mut bytes).transpose() {
                let terminate = command.is_err();
                if send.blocking_send(command).is_err() || terminate {
                    break;
                }
            }
        })?;
    emit(json!({"event":"ready","version":VERSION}))?;
    let start = tokio::time::timeout(Duration::from_secs(30), commands.recv())
        .await?
        .transpose()?;
    let (code, mut cols, mut rows) = match start {
        Some(Command::Start {
            version: VERSION,
            code,
            cols,
            rows,
        }) => (Zeroizing::new(code), cols, rows),
        None | Some(Command::Close) => return Ok(()),
        _ => return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid bridge start").into()),
    };
    let secret = AccessCode::parse(code.as_bytes())?;
    drop(code);
    let mut trust_error = None;
    let connected = target
        .connect(
            secret,
            async |identity| {
                let decision = async {
                    emit(json!({"event":"identity","fingerprint":identity.to_string()}))?;
                    wait_for_trust(&mut commands, &mut cols, &mut rows).await
                }
                .await;
                match decision {
                    Ok(accepted) => accepted,
                    Err(error) => {
                        trust_error = Some(error);
                        false
                    }
                }
            },
            || {
                let _ = emit(json!({"event":"waiting"}));
            },
        )
        .await;
    if let Some(error) = trust_error {
        return Err(error.into());
    }
    let mut live = Live::new(connected?)?;
    emit(json!({"event":"connected","can_control":live.can_control}))?;
    let mut heartbeats = tokio::time::interval(Duration::from_millis(650));
    let mut last = tokio::time::Instant::now().checked_sub(Duration::from_secs(1));
    let mut layout: Option<Layout> = None;
    let mut sequence = 0u64;
    let result: Result<()> = async {
        loop {
            tokio::select! {
                packet = live.control.recv() => {
                    if !live.update(packet) { break }
                    if let Some(state) = &live.state {
                        emit(json!({"event":"desktop","width":state.width,"height":state.height,
                            "can_control":state.can_input,"remote_mode":live.remote_mode}))?;
                    }
                }
                _ = heartbeats.tick() => {
                    if live.view.has_ended() { break }
                    live.send(live.action(ActionKind::Heartbeat));
                }
                frame = live.view.next_frame() => {
                    let Some(frame) = frame? else { break };
                    if last.is_none_or(|last| last.elapsed() >= Duration::from_millis(180)) {
                        last = Some(tokio::time::Instant::now());
                        let Some((image, next)) = bridge_image(&frame, live.viewport, cols, rows) else {
                            layout = None;
                            continue;
                        };
                        layout = Some(next);
                        sequence += 1;
                        emit(json!({"event":"frame","sequence":sequence,"lines":image}))?;
                    }
                }
                command = commands.recv() => match command.transpose()? {
                    Some(Command::Size { cols: width, rows: height }) => {
                        live.release();
                        cols = width;
                        rows = height;
                        layout = None;
                    }
                    Some(Command::Local { text }) if text.len() <= 128 => {
                        match live.command(&text).await {
                            CommandResult::Quit => break,
                            CommandResult::Status(text) => emit(json!({"event":"status","text":text,
                                "remote_mode":live.remote_mode}))?,
                        }
                    }
                    Some(Command::Keys { codes }) if live.remote_mode && (1..=6).contains(&codes.len()) => {
                        if codes.iter().any(|code| !(0x0007_0004..=0x0007_00e7).contains(code)) { break }
                        for &code in &codes { live.transmit(code, true); }
                        for &code in codes.iter().rev() { live.transmit(code, false); }
                    }
                    Some(Command::Pointer { col, row, button, down }) if button <= 5 => {
                        if let Some((x, y)) = layout.and_then(|layout| layout.point(col, row.saturating_add(1))) {
                            let kind = if button == 0 { ActionKind::Move } else { ActionKind::Button };
                            live.pointer(Action { x, y, code: u32::from(button), down, ..live.action(kind) });
                        } else if !down { live.release(); }
                    }
                    Some(Command::Release) => {
                        live.local();
                        emit(json!({"event":"status","text":"Local command mode.","remote_mode":false}))?;
                    }
                    Some(Command::Close) | None => break,
                    _ => {}
                }
            }
        }
        Ok(())
    }.await;
    live.close();
    let _ = emit(json!({"event":"ended"}));
    result
}

fn read_command(input: &mut impl BufRead, bytes: &mut Vec<u8>) -> io::Result<Option<Command>> {
    bytes.clear();
    let result = match input.take(INPUT_LIMIT + 1).read_until(b'\n', bytes) {
        Ok(0) => Ok(None),
        Ok(count) if count <= INPUT_LIMIT as usize => serde_json::from_slice(bytes)
            .map(Some)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "invalid bridge JSON")),
        Ok(_) => Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "bridge input exceeds limit",
        )),
        Err(error) => Err(error),
    };
    bytes.fill(0);
    result
}

async fn wait_for_trust(
    commands: &mut mpsc::Receiver<io::Result<Command>>,
    cols: &mut u16,
    rows: &mut u16,
) -> io::Result<bool> {
    let wait = async {
        loop {
            match commands.recv().await.transpose()? {
                Some(Command::Trust { accept }) => return Ok(accept),
                None | Some(Command::Close) => return Ok(false),
                Some(Command::Size {
                    cols: width,
                    rows: height,
                }) => {
                    *cols = width;
                    *rows = height;
                }
                Some(_) => {}
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(25), wait)
        .await
        .unwrap_or(Ok(false))
}

fn emit(value: Value) -> io::Result<()> {
    let mut output = io::stdout().lock();
    serde_json::to_writer(&mut output, &value)?;
    output.write_all(b"\n")?;
    output.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distinguishes_bad_input_from_eof_and_erases_input_buffer() {
        let mut bytes = Vec::new();
        assert!(matches!(read_command(&mut &b""[..], &mut bytes), Ok(None)));
        assert!(matches!(
            read_command(&mut &b"{invalid}\n"[..], &mut bytes),
            Err(error) if error.kind() == io::ErrorKind::InvalidData
        ));
        assert!(bytes.iter().all(|byte| *byte == 0));
    }

    #[tokio::test]
    async fn viewport_updates_do_not_interrupt_identity_confirmation() -> io::Result<()> {
        let (send, mut commands) = mpsc::channel(4);
        send.try_send(Ok(Command::Size {
            cols: 100,
            rows: 34,
        }))
        .ok()
        .unwrap();
        send.try_send(Ok(Command::Release)).ok().unwrap();
        send.try_send(Ok(Command::Trust { accept: true }))
            .ok()
            .unwrap();
        let (mut cols, mut rows) = (80, 24);
        assert!(wait_for_trust(&mut commands, &mut cols, &mut rows).await?);
        assert_eq!((cols, rows), (100, 34));
        Ok(())
    }
}
