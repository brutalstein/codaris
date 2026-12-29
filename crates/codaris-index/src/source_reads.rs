//! Bounded native file I/O; SQLite writes and result ordering stay on the caller.
use crate::{FileIdentity, FileStamp};
use codaris_core::MAX_SOURCE_BYTES;
use std::io::{self, Read};
use std::path::Path;
#[cfg(test)]
use std::path::PathBuf;
#[cfg(test)]
use std::sync::mpsc::{self, Receiver, SyncSender};
#[cfg(test)]
use std::thread::{self, JoinHandle};

#[cfg(test)]
type ReadResult = io::Result<Vec<u8>>;
#[cfg(test)]
type Job = (usize, PathBuf);

/// Read a single regular in-root file into `buf` (reusing its allocation) and
/// return its live metadata stamp and file/volume identity.
///
/// On Windows, opens the file once with `FILE_FLAG_OPEN_REPARSE_POINT |
/// FILE_FLAG_OPEN_NO_RECALL | FILE_FLAG_SEQUENTIAL_SCAN` and verifies handle
/// metadata before and after reading so concurrent writers cannot poison the
/// stat cache.
#[cfg(windows)]
pub(super) fn read_one_into_with_meta(
    path: &Path,
    fs_kind: codaris_core::win_meta::WindowsFsKind,
    buf: &mut Vec<u8>,
) -> io::Result<(FileStamp, FileIdentity)> {
    let mut file = codaris_core::win_meta::open_for_verified_read(path)?;
    let pre = codaris_core::win_meta::query_handle_meta_from_file_for_fs(&file, fs_kind)?;
    if pre.is_directory
        || pre.delete_pending
        || pre.is_reparse_point()
        || pre.is_cloud_only()
        || pre.size_bytes > MAX_SOURCE_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "source no longer eligible",
        ));
    }
    buf.clear();
    let expected_len = pre.size_bytes as usize;
    let needed = expected_len.saturating_add(1);
    if buf.capacity() < needed {
        buf.reserve(needed - buf.len());
    }
    (&mut file).take(MAX_SOURCE_BYTES + 1).read_to_end(buf)?;
    if (buf.len() as u64) > MAX_SOURCE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "source no longer eligible",
        ));
    }
    let post = codaris_core::win_meta::query_handle_meta_from_file_for_fs(&file, fs_kind)?;
    let stable = (buf.len() as u64) == pre.size_bytes
        && pre.size_bytes == post.size_bytes
        && pre.mtime_sec == post.mtime_sec
        && pre.mtime_nsec == post.mtime_nsec
        && pre.ctime_sec == post.ctime_sec
        && pre.ctime_nsec == post.ctime_nsec
        && pre.volume_serial == post.volume_serial
        && pre.file_id_lo == post.file_id_lo
        && pre.file_id_hi == post.file_id_hi
        && pre.freshness_attributes() == post.freshness_attributes()
        && !post.delete_pending
        && !post.is_reparse_point()
        && !post.is_cloud_only();
    if stable {
        Ok((
            FileStamp::from_windows(&post),
            FileIdentity::from_windows(&post),
        ))
    } else {
        Ok((FileStamp::default(), FileIdentity::default()))
    }
}

#[cfg(not(windows))]
pub(super) fn read_one_into_with_meta(
    path: &Path,
    buf: &mut Vec<u8>,
) -> io::Result<(FileStamp, FileIdentity)> {
    // Recheck immediately before opening: queued paths can change after walking.
    let lmeta = std::fs::symlink_metadata(path)?;
    if !lmeta.file_type().is_file()
        || codaris_core::is_cloud_only(&lmeta)
        || lmeta.len() > MAX_SOURCE_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "source no longer eligible",
        ));
    }
    let mut file = std::fs::File::open(path)?;
    let pre = file.metadata()?;
    if !pre.file_type().is_file()
        || codaris_core::is_cloud_only(&pre)
        || pre.len() > MAX_SOURCE_BYTES
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "source no longer eligible",
        ));
    }
    let pre_stamp = crate::file_stamp(&pre);
    let pre_id = crate::file_identity(&pre);
    buf.clear();
    let needed = (pre.len() as usize).saturating_add(1);
    if buf.capacity() < needed {
        buf.reserve(needed - buf.len());
    }
    (&mut file).take(MAX_SOURCE_BYTES + 1).read_to_end(buf)?;
    if (buf.len() as u64) > MAX_SOURCE_BYTES {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "source no longer eligible",
        ));
    }
    let post = file.metadata()?;
    let post_stamp = crate::file_stamp(&post);
    let post_id = crate::file_identity(&post);
    let stable = (buf.len() as u64) == pre.len()
        && pre.len() == post.len()
        && pre_stamp == post_stamp
        && pre_id == post_id
        && crate::file_identity(&lmeta) == pre_id;
    if stable {
        Ok((post_stamp, post_id))
    } else {
        Ok((FileStamp::default(), FileIdentity::default()))
    }
}

#[cfg(test)]
pub(super) fn read_one(path: &Path) -> ReadResult {
    let mut bytes = Vec::new();
    #[cfg(windows)]
    read_one_into_with_meta(
        path,
        codaris_core::win_meta::WindowsFsKind::Ntfs,
        &mut bytes,
    )?;
    #[cfg(not(windows))]
    read_one_into_with_meta(path, &mut bytes)?;
    Ok(bytes)
}

#[cfg(test)]
struct Pool {
    jobs: Vec<SyncSender<Job>>,
    results: Receiver<(usize, ReadResult)>,
    workers: Vec<JoinHandle<()>>,
}

#[cfg(test)]
impl Pool {
    fn new(width: usize) -> io::Result<Self> {
        let (results_tx, results) = mpsc::sync_channel(width);
        let mut pool = Self {
            jobs: Vec::new(),
            results,
            workers: Vec::new(),
        };
        for number in 0..width {
            let (jobs, receiver) = mpsc::sync_channel::<Job>(1);
            let results = results_tx.clone();
            let worker = thread::Builder::new()
                .name(format!("codaris-read-{number}"))
                .spawn(move || {
                    while let Ok((slot, path)) = receiver.recv() {
                        if results.send((slot, read_one(&path))).is_err() {
                            break;
                        }
                    }
                })?;
            pool.jobs.push(jobs);
            pool.workers.push(worker);
        }
        Ok(pool)
    }

    fn read(&self, paths: &[PathBuf]) -> io::Result<Vec<ReadResult>> {
        for (slot, path) in paths.iter().enumerate() {
            self.jobs[slot]
                .send((slot, path.clone()))
                .map_err(|_| io::Error::other("source reader disconnected"))?;
        }
        let mut ordered: Vec<Option<ReadResult>> =
            std::iter::repeat_with(|| None).take(paths.len()).collect();
        for _ in paths {
            let (slot, result) = self
                .results
                .recv()
                .map_err(|_| io::Error::other("source reader disconnected"))?;
            ordered[slot] = Some(result);
        }
        ordered
            .into_iter()
            .map(|result| result.ok_or_else(|| io::Error::other("source read missing")))
            .collect()
    }
}

#[cfg(test)]
impl Drop for Pool {
    fn drop(&mut self) {
        self.jobs.clear();
        for worker in self.workers.drain(..) {
            let _ = worker.join();
        }
    }
}

#[cfg(test)]
pub(super) struct SourceReads {
    width: usize,
    pool: Option<Pool>,
    attempted: bool,
}

#[cfg(test)]
impl SourceReads {
    pub(super) fn new(width: usize) -> Self {
        Self {
            width: width.clamp(1, 8),
            pool: None,
            attempted: false,
        }
    }

    pub(super) fn read(&mut self, paths: &[PathBuf]) -> io::Result<Vec<ReadResult>> {
        if paths.len() > self.width {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "source batch exceeds reader capacity",
            ));
        }
        if paths.len() > 1 && !self.attempted {
            self.attempted = true;
            // Resource pressure must not make a readable project unindexable.
            self.pool = Pool::new(self.width).ok();
        }
        match &self.pool {
            Some(pool) => pool.read(paths),
            None => Ok(paths.iter().map(|path| read_one(path)).collect()),
        }
    }
}

#[cfg(test)]
#[allow(clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn batches_keep_order_errors_and_memory_bounds_across_reuse() {
        let root = tempfile::tempdir().expect("fixture");
        let first = root.path().join("first.rs");
        let large = root.path().join("large.rs");
        let missing = root.path().join("missing.rs");
        std::fs::write(&first, "first").expect("source");
        std::fs::write(&large, vec![b'x'; MAX_SOURCE_BYTES as usize]).expect("large");
        let mut reader = SourceReads::new(2);
        let batch = reader.read(&[large, first.clone()]).expect("batch");
        assert_eq!(
            batch[0].as_ref().expect("bounded large").len(),
            MAX_SOURCE_BYTES as usize
        );
        assert_eq!(batch[1].as_ref().expect("first"), b"first");
        let batch = reader
            .read(&[missing, first.clone()])
            .expect("reused batch");
        assert_eq!(
            batch[0].as_ref().expect_err("missing").kind(),
            io::ErrorKind::NotFound
        );
        assert_eq!(batch[1].as_ref().expect("first"), b"first");
        std::fs::write(&first, vec![b'x'; MAX_SOURCE_BYTES as usize + 1]).expect("oversized");
        assert_eq!(
            read_one(&first).expect_err("oversized").kind(),
            io::ErrorKind::PermissionDenied
        );
        assert!(reader
            .read(&[first.clone(), first.clone(), first.clone()])
            .is_err());
        std::fs::write(&first, "first").expect("restore");
        let mut serial = SourceReads::new(2);
        serial.attempted = true;
        let fallback = serial
            .read(&[first.clone(), first])
            .expect("serial fallback");
        assert!(serial.pool.is_none());
        assert_eq!(fallback[0].as_ref().expect("fallback source"), b"first");
    }
}
