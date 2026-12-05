use std::{
    io::{self, Read, Write},
    thread,
    time::Duration,
};

use nexdesk_media::ControlPipe;
use nexdesk_session::{
    envelope::{decode, encode},
    terminal::{CHUNK, Reply, Request, Size},
};
use portable_pty::{Child, CommandBuilder, MasterPty, PtySize, native_pty_system};
use tokio::sync::{mpsc, oneshot, watch};

#[allow(unsafe_code)]
#[cfg_attr(unix, path = "shell_unix.rs")]
#[cfg_attr(windows, path = "shell_windows.rs")]
mod platform;

pub(crate) fn ordinary_user() -> bool {
    platform::ordinary_user()
}

pub(crate) async fn serve(mut pipe: ControlPipe, mut stopped: watch::Receiver<bool>) {
    if *stopped.borrow() {
        return;
    }
    let packet = tokio::select! {
        biased;
        _ = stopped.changed() => return,
        packet = tokio::time::timeout(Duration::from_secs(12), pipe.recv()) => packet.ok().flatten(),
    };
    let Some((id, Request::Open { size }, bytes)) = packet.as_deref().and_then(decode::<Request>)
    else {
        return;
    };
    if !size.valid() || !bytes.is_empty() {
        return;
    }
    let pty = tokio::task::spawn_blocking(move || Pty::start(size));
    let Some(Ok(pty)) = (tokio::select! {
        biased;
        _ = stopped.changed() => return,
        ready = pty => ready.ok(),
    }) else {
        finish(&pipe, &stopped, id, Reply::Unavailable);
        return;
    };
    let opened = tokio::select! {
        biased;
        _ = stopped.changed() => false,
        sent = send(&pipe, id, Reply::Opened, Vec::new()) => sent,
    };
    if !opened {
        return;
    }
    let Pty {
        resize,
        mut process_done,
        mut output,
        input,
    } = pty;
    loop {
        tokio::select! {
            biased;
            _ = stopped.changed() => break,
            packet = pipe.recv() => {
                let Some((_, request, bytes)) = packet.as_deref().and_then(decode::<Request>) else { break };
                match request {
                    Request::Input if (1..=CHUNK).contains(&bytes.len()) => {
                        if input.try_send(bytes).is_err() { break }
                    }
                    Request::Resize { size } if size.valid() && bytes.is_empty() => {
                        if resize.send(size).is_err() { break }
                    }
                    _ => break,
                }
            }
            frame = output.recv() => {
                let Some(data) = frame else { break };
                let sent = tokio::select! {
                    biased;
                    _ = stopped.changed() => false,
                    sent = send(&pipe, id, Reply::Output, data) => sent,
                };
                if !sent { break }
            }
            _ = &mut process_done => break,
        }
    }
    drop(input);
    drop(output);
    drop(resize);
    if finish(&pipe, &stopped, id, Reply::Ended) {
        tokio::select! {
            _ = stopped.changed() => {},
            _ = tokio::time::sleep(Duration::from_millis(50)) => {},
        }
    }
}

fn finish(pipe: &ControlPipe, stopped: &watch::Receiver<bool>, id: u64, reply: Reply) -> bool {
    !*stopped.borrow() && encode(id, &reply, Vec::new()).is_some_and(|packet| pipe.send(&packet))
}

async fn send(pipe: &ControlPipe, id: u64, reply: Reply, data: Vec<u8>) -> bool {
    let Some(packet) = encode(id, &reply, data) else {
        return false;
    };
    tokio::time::timeout(Duration::from_secs(8), pipe.send_wait(&packet))
        .await
        .unwrap_or(false)
}

struct Pty {
    output: mpsc::Receiver<Vec<u8>>,
    input: mpsc::Sender<Vec<u8>>,
    resize: watch::Sender<Size>,
    process_done: oneshot::Receiver<()>,
}

struct Process {
    master: Box<dyn MasterPty + Send>,
    child: Box<dyn Child + Send + Sync>,
    scope: platform::ProcessScope,
}

impl Pty {
    fn start(size: Size) -> Result<Self, Box<dyn std::error::Error + Send + Sync>> {
        if !ordinary_user() {
            return Err(io::Error::other("Shell requires an ordinary user").into());
        }
        let command = command()?;
        let pair = native_pty_system().openpty(dimensions(size))?;
        let mut reader = pair.master.try_clone_reader()?;
        let mut writer = pair.master.take_writer()?;
        let (send_output, output) = mpsc::channel(16);
        let (input, mut receive_input) = mpsc::channel::<Vec<u8>>(64);
        #[cfg(windows)]
        let (mut cursor, cursor_ready) = platform::StartupCursor::new(input.clone());
        thread::Builder::new()
            .name("nexdesk-pty-input".into())
            .spawn(move || {
                while let Some(bytes) = receive_input.blocking_recv() {
                    if writer
                        .write_all(&bytes)
                        .and_then(|_| writer.flush())
                        .is_err()
                    {
                        break;
                    }
                }
            })?;
        thread::Builder::new()
            .name("nexdesk-pty-output".into())
            .spawn(move || {
                let mut bytes = [0; CHUNK];
                let mut delivering = true;
                while let Ok(size) = reader.read(&mut bytes) {
                    if size == 0 {
                        break;
                    }
                    #[cfg(windows)]
                    cursor.observe(&bytes[..size]);
                    // The ConPTY close operation can emit a final frame after the receiver stops.
                    if delivering {
                        delivering = send_output.blocking_send(bytes[..size].to_vec()).is_ok();
                    }
                }
            })?;
        let mut child = pair.slave.spawn_command(command)?;
        drop(pair.slave);
        let scope = match platform::ProcessScope::new(child.as_ref()) {
            Ok(scope) => scope,
            Err(error) => {
                let _ = child.kill();
                let _ = child.wait();
                drop(output);
                return Err(error.into());
            }
        };
        #[cfg(windows)]
        let _ = cursor_ready.recv_timeout(Duration::from_millis(1500));
        let process = Process {
            master: pair.master,
            child,
            scope,
        };
        let (resize, sizes) = watch::channel(size);
        let (done, process_done) = oneshot::channel();
        thread::Builder::new()
            .name("nexdesk-pty-process".into())
            .spawn(move || {
                process.run(sizes);
                let _ = done.send(());
            })?;
        Ok(Self {
            resize,
            process_done,
            output,
            input,
        })
    }
}

impl Process {
    fn run(mut self, mut sizes: watch::Receiver<Size>) {
        loop {
            match sizes.has_changed() {
                Err(_) => return,
                Ok(true) => {
                    let size = *sizes.borrow_and_update();
                    if self.master.resize(dimensions(size)).is_err() {
                        return;
                    }
                }
                Ok(false) => {}
            }
            if self.has_exited() {
                return;
            }
            thread::sleep(Duration::from_millis(50));
        }
    }

    fn has_exited(&mut self) -> bool {
        #[cfg(unix)]
        {
            self.scope.has_exited()
        }
        #[cfg(windows)]
        {
            self.child.try_wait().is_ok_and(|status| status.is_some())
        }
    }
}

impl Drop for Process {
    fn drop(&mut self) {
        self.scope.terminate();
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn dimensions(size: Size) -> PtySize {
    PtySize {
        cols: size.cols,
        rows: size.rows,
        pixel_width: 0,
        pixel_height: 0,
    }
}

fn command() -> io::Result<CommandBuilder> {
    let mut command = platform::command()?;
    command.env_clear();
    for name in [
        "HOME",
        "USER",
        "LOGNAME",
        "LANG",
        "LC_CTYPE",
        "PATH",
        "SystemRoot",
        "SystemDrive",
        "TEMP",
        "TMP",
        "USERPROFILE",
        "USERNAME",
        "HOMEDRIVE",
        "HOMEPATH",
        "PATHEXT",
    ] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    command.env("TERM", "xterm");
    Ok(command)
}

#[cfg(all(test, feature = "webrtc"))]
mod tests {
    use super::*;
    use nexdesk_media::{
        CaptureTarget, Codec, ControllerOffer, DesktopMediaSettings, HostMedia, IceOptions,
        MediaConfig,
    };

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "requires local ICE and an ordinary user with PTY access"]
    async fn revoking_an_active_shell_does_not_wait_for_sctp_drain()
    -> Result<(), Box<dyn std::error::Error>> {
        assert!(ordinary_user());
        let capture = CaptureTarget::Pattern;
        let media = HostMedia::new(MediaConfig {
            capture,
            codec: Codec::H264,
            fps: 2,
            audio_probe: false,
            #[cfg(windows)]
            prefer_mf_h264: false,
        })?;
        let offer = ControllerOffer::routed(IceOptions::Lan, true).await?;
        let (_peer, answer, mut pipes) = media
            .answer_routed(
                offer.sdp(),
                DesktopMediaSettings {
                    capture,
                    extended: true,
                    audio: false,
                    encoding: None,
                    start_paused: false,
                },
                IceOptions::Lan,
                true,
            )
            .await?;
        let mut view = offer.apply_answer(&answer).await?;
        let mut shell = view.take_pipes().unwrap().shell.unwrap();
        let (stop, stopped) = watch::channel(false);
        let task = tokio::spawn(serve(pipes.shell.take().unwrap(), stopped));
        assert!(tokio::time::timeout(Duration::from_secs(3), shell.wait_open()).await?);
        assert!(
            shell.send(
                &encode(
                    1,
                    &Request::Open {
                        size: Size { cols: 80, rows: 24 }
                    },
                    Vec::new()
                )
                .unwrap()
            )
        );
        let opened = tokio::time::timeout(Duration::from_secs(5), shell.recv())
            .await?
            .unwrap();
        assert!(matches!(
            decode::<Reply>(&opened),
            Some((1, Reply::Opened, _))
        ));
        stop.send(true)?;
        tokio::time::timeout(Duration::from_millis(100), task).await??;
        Ok(())
    }
}
