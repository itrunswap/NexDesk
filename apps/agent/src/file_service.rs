use std::{
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use nexdesk_files::{BLOCK, FileError, FileReply, FileRequest, Outgoing, Root, TransferStore};
use nexdesk_media::ControlPipe;
use nexdesk_session::collaboration::{Capabilities, decode, encode};
use tokio::{sync::watch, task::JoinHandle};

type FileResult = Result<(FileReply, Vec<u8>), FileError>;

struct FileJob {
    id: u64,
    worker: JoinHandle<FileResult>,
    canceled: Arc<AtomicBool>,
}

impl FileJob {
    async fn reply(&mut self) -> (u64, FileResult) {
        (
            self.id,
            (&mut self.worker).await.unwrap_or(Err(FileError::Io)),
        )
    }

    fn cancel(&self) {
        self.canceled.store(true, Ordering::Release);
    }
}

impl Drop for FileJob {
    fn drop(&mut self) {
        self.cancel();
        self.worker.abort();
    }
}

enum Input {
    Packet(Option<Vec<u8>>),
    Opened((u64, FileResult)),
    Committed((u64, FileResult)),
}

pub(crate) struct FileService {
    pub scope: Option<(Arc<Root>, Arc<Mutex<TransferStore>>)>,
    pub capabilities: Capabilities,
    pub revoked: watch::Receiver<u64>,
    pub shutdown: watch::Receiver<bool>,
}

impl FileService {
    pub async fn run(mut self, mut pipe: ControlPipe, mut stopped: watch::Receiver<bool>) {
        let mut opening: Option<FileJob> = None;
        let mut committing: Option<(u64, FileJob)> = None;
        loop {
            let event = tokio::select! {
                biased;
                _ = self.revoked.changed() => break,
                _ = self.shutdown.changed() => break,
                _ = stopped.changed() => break,
                result = async {
                    opening.as_mut().expect("opening worker").reply().await
                }, if opening.is_some() => Input::Opened(result),
                result = async {
                    committing.as_mut().expect("commit worker").1.reply().await
                }, if committing.is_some() => Input::Committed(result),
                packet = pipe.recv() => Input::Packet(packet),
            };
            let (id, result) = match event {
                Input::Opened(response) => {
                    opening = None;
                    response
                }
                Input::Committed(response) => {
                    committing = None;
                    response
                }
                Input::Packet(packet) => {
                    let Some((id, request, bytes)) =
                        packet.as_deref().and_then(decode::<FileRequest>)
                    else {
                        break;
                    };
                    if bytes.len() > BLOCK || !self.allows(&request) {
                        (id, Err(FileError::Denied))
                    } else if let Some(scope) = self.scope.clone() {
                        let read_pending = matches!(
                            request,
                            FileRequest::ReadOpen { .. } | FileRequest::ReadBlock { .. }
                        ) && opening.is_some();
                        let commit_id = match request {
                            FileRequest::Commit { id } => Some(id),
                            _ => None,
                        };
                        if read_pending || commit_id.is_some() && committing.is_some() {
                            (id, Err(FileError::Limit))
                        } else {
                            let begin_read = matches!(request, FileRequest::ReadOpen { .. });
                            if let FileRequest::Cancel { id: transfer } = request
                                && bytes.is_empty()
                            {
                                if let Some(active) = &opening {
                                    active.cancel();
                                }
                                if let Some((pending, active)) = &committing
                                    && *pending == transfer
                                {
                                    active.cancel();
                                }
                            }
                            let mut job = self.worker(id, scope, stopped.clone(), request, bytes);
                            if begin_read {
                                opening = Some(job);
                                continue;
                            }
                            if let Some(transfer) = commit_id {
                                committing = Some((transfer, job));
                                continue;
                            }
                            tokio::select! {
                                biased;
                                _ = self.revoked.changed() => break,
                                _ = self.shutdown.changed() => break,
                                _ = stopped.changed() => break,
                                response = job.reply() => response,
                            }
                        }
                    } else {
                        (id, Err(FileError::Denied))
                    }
                }
            };
            if self.revoked.has_changed().unwrap_or(true)
                || self.shutdown.has_changed().unwrap_or(true)
                || stopped.has_changed().unwrap_or(true)
            {
                break;
            }
            let (reply, block): (Result<FileReply, FileError>, Vec<u8>) = match result {
                Ok((reply, block)) => (Ok(reply), block),
                Err(error) => (Err(error), Vec::new()),
            };
            let packet = encode(id, &reply, block)
                .or_else(|| encode(id, &Err::<FileReply, _>(FileError::Limit), Vec::new()));
            let Some(packet) = packet else { break };
            let sent = tokio::select! {
                biased;
                _ = self.revoked.changed() => false,
                _ = self.shutdown.changed() => false,
                _ = stopped.changed() => false,
                sent = tokio::time::timeout(Duration::from_secs(10), pipe.send_wait(&packet)) => sent.unwrap_or(false),
            };
            if !sent {
                break;
            }
        }
    }

    fn worker(
        &self,
        id: u64,
        (root, transfers): (Arc<Root>, Arc<Mutex<TransferStore>>),
        stopped: watch::Receiver<bool>,
        request: FileRequest,
        bytes: Vec<u8>,
    ) -> FileJob {
        let revoked = self.revoked.clone();
        let shutdown = self.shutdown.clone();
        let canceled = Arc::new(AtomicBool::new(false));
        let cancellation = canceled.clone();
        let worker = tokio::task::spawn_blocking(move || {
            execute(&root, &transfers, request, &bytes, &cancellation, || {
                revoked.has_changed().unwrap_or(true)
                    || shutdown.has_changed().unwrap_or(true)
                    || stopped.has_changed().unwrap_or(true)
            })
        });
        FileJob {
            id,
            worker,
            canceled,
        }
    }

    fn allows(&self, request: &FileRequest) -> bool {
        match request {
            FileRequest::List { .. } | FileRequest::Cancel { .. } => self.capabilities.any_files(),
            FileRequest::ReadOpen { .. } | FileRequest::ReadBlock { .. } => {
                self.capabilities.includes(Capabilities::FILE_READ)
            }
            _ => self.capabilities.includes(Capabilities::FILE_WRITE),
        }
    }
}

fn execute(
    root: &Root,
    transfers: &Mutex<TransferStore>,
    request: FileRequest,
    bytes: &[u8],
    cancellation: &Arc<AtomicBool>,
    interrupted: impl Fn() -> bool,
) -> FileResult {
    if let FileRequest::Commit { id } = request {
        if !bytes.is_empty() {
            return Err(FileError::Invalid);
        }
        let reply = TransferStore::commit_shared(transfers, id, cancellation, interrupted)?;
        return Ok((reply, Vec::new()));
    }
    let canceled = || cancellation.load(Ordering::Acquire) || interrupted();
    if let FileRequest::ReadOpen { path, expected } = request {
        if !bytes.is_empty() {
            return Err(FileError::Invalid);
        }
        let reader = Outgoing::open(root, &path, expected.as_ref(), canceled)?;
        let mut store = transfers.lock().map_err(|_| FileError::Io)?;
        if canceled() {
            return Err(FileError::Canceled);
        }
        return Ok((store.install_reader(reader), Vec::new()));
    }
    transfers
        .lock()
        .map_err(|_| FileError::Io)?
        .execute(root, request, bytes, canceled)
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;

    use super::*;
    use nexdesk_files::{Conflict, Opened, RelativePath, Stamp};

    #[test]
    fn the_file_hash_is_cancelable_without_holding_the_shared_store() {
        let directory = tempfile::tempdir().unwrap();
        std::fs::write(directory.path().join("example.txt"), vec![42; 256 * 1024]).unwrap();
        let root = Root::open(directory.path()).unwrap();
        let transfers = Mutex::new(TransferStore::default());
        let cancellation = Arc::new(AtomicBool::new(false));
        let result = execute(
            &root,
            &transfers,
            FileRequest::ReadOpen {
                path: RelativePath(vec!["example.txt".into()]),
                expected: None,
            },
            &[],
            &cancellation,
            || {
                assert!(transfers.try_lock().is_ok());
                true
            },
        );
        assert!(matches!(result, Err(FileError::Canceled)));
        let result = execute(
            &root,
            &transfers,
            FileRequest::ReadBlock { offset: 0 },
            &[],
            &cancellation,
            || false,
        );
        assert!(matches!(result, Err(FileError::Invalid)));
    }

    fn stage_upload(
        root: &Root,
        store: &mut TransferStore,
        id: u64,
        bytes: &[u8],
        conflict: Conflict,
    ) -> Stamp {
        let stamp = Stamp {
            size: bytes.len() as u64,
            sha256: ring::digest::digest(&ring::digest::SHA256, bytes)
                .as_ref()
                .try_into()
                .unwrap(),
        };
        let opened = store.execute(
            root,
            FileRequest::WriteOpen {
                id,
                path: RelativePath(vec!["upload.bin".into()]),
                stamp: stamp.clone(),
                conflict,
            },
            &[],
            || false,
        );
        assert!(matches!(
            opened,
            Ok((
                FileReply::Destination {
                    status: Opened::Writing { offset: 0 }
                },
                _
            ))
        ));
        for (index, block) in bytes.chunks(BLOCK).enumerate() {
            store
                .execute(
                    root,
                    FileRequest::WriteBlock {
                        id,
                        offset: (index * BLOCK) as u64,
                    },
                    block,
                    || false,
                )
                .unwrap();
        }
        stamp
    }

    #[test]
    fn listing_and_cancellation_can_run_during_commit_verification() {
        let directory = tempfile::tempdir().unwrap();
        let existing = directory.path().join("upload.bin");
        std::fs::write(&existing, b"existing").unwrap();
        let root = Root::open(directory.path()).unwrap();
        let mut store = TransferStore::default();
        stage_upload(&root, &mut store, 1, &[42; 256 * 1024], Conflict::Replace);
        let transfers = Mutex::new(store);
        let cancellation = Arc::new(AtomicBool::new(false));
        let first_check = Cell::new(true);
        let result = execute(
            &root,
            &transfers,
            FileRequest::Commit { id: 1 },
            &[],
            &cancellation,
            || {
                // Skip the check before reserving the writer. The next check
                // runs inside the chunked hash with the store unlocked.
                if first_check.replace(false) {
                    return false;
                }
                let mut store = transfers
                    .try_lock()
                    .expect("verification holds the store lock");
                let listed = store.execute(
                    &root,
                    FileRequest::List {
                        path: RelativePath(vec![]),
                        after: None,
                    },
                    &[],
                    || false,
                );
                assert!(matches!(listed, Ok((FileReply::Page { .. }, _))));
                store
                    .execute(&root, FileRequest::Cancel { id: 2 }, &[], || false)
                    .unwrap();
                assert!(!cancellation.load(Ordering::Acquire));
                store
                    .execute(&root, FileRequest::Cancel { id: 1 }, &[], || false)
                    .unwrap();
                assert!(cancellation.load(Ordering::Acquire));
                false
            },
        );
        assert!(matches!(result, Err(FileError::Canceled)));
        assert_eq!(std::fs::read(&existing).unwrap(), b"existing");
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_completed_upload_replays_the_same_name_after_reconnecting() {
        let directory = tempfile::tempdir().unwrap();
        let root = Root::open(directory.path()).unwrap();
        let mut store = TransferStore::default();
        let content = b"uploaded";
        let stamp = stage_upload(&root, &mut store, 1, content, Conflict::KeepBoth);
        let transfers = Mutex::new(store);
        for _ in 0..2 {
            let cancellation = Arc::new(AtomicBool::new(false));
            let result = execute(
                &root,
                &transfers,
                FileRequest::Commit { id: 1 },
                &[],
                &cancellation,
                || false,
            );
            assert!(
                matches!(result, Ok((FileReply::Complete { name: Some(name) }, _)) if name == "upload.bin")
            );
        }
        let opened = transfers.lock().unwrap().execute(
            &root,
            FileRequest::WriteOpen {
                id: 1,
                path: RelativePath(vec!["upload.bin".into()]),
                stamp,
                conflict: Conflict::KeepBoth,
            },
            &[],
            || false,
        );
        assert!(
            matches!(opened, Ok((FileReply::Destination { status: Opened::Complete { name: Some(name) } }, _)) if name == "upload.bin")
        );
        assert_eq!(
            std::fs::read(directory.path().join("upload.bin")).unwrap(),
            content
        );
        assert_eq!(std::fs::read_dir(directory.path()).unwrap().count(), 1);
    }
}
