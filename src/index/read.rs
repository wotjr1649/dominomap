use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
    sync::mpsc::sync_channel,
    thread,
};

use anyhow::{Context, Result};
use sha2::{Digest, Sha256};

// Threads that read and hash, counting the caller.
const THREADS: usize = 8;
// A helper keeps at most this much of one file. It hashes a larger file in
// pieces, or hands it to the caller when the contents are needed.
const KEEP: usize = 128 * 1024;
// Results a helper may queue. Counting the one it is handing over, all helpers
// hold at most (THREADS - 1) * (AHEAD + 1) * (KEEP + 1) bytes of file contents,
// about 15 MiB. Each thread also has one read buffer of KEEP + 1 bytes.
const AHEAD: usize = 16;

pub(super) struct Source {
    pub key: Vec<u8>,
    // Present unless a known key was given and the file still matched it or was
    // too large to keep.
    pub bytes: Option<Vec<u8>>,
}

enum Loaded {
    Done(Source),
    // The caller needs a file too large for a helper: it continues this read.
    Rest(Sha256, Vec<u8>, File),
}

// Fill the buffer unless the file ends first, and return the length read. A
// short read alone does not establish EOF.
fn fill(file: &mut File, buffer: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buffer.len() {
        match file.read(&mut buffer[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}

// `buffer` holds KEEP + 1 bytes and is reused, so threads do not allocate and
// free a large block for every file.
fn load(
    path: &Path,
    mut sum: Sha256,
    known: Option<&[u8]>,
    buffer: &mut [u8],
) -> io::Result<Loaded> {
    let mut file = File::open(path)?;
    let mut filled = fill(&mut file, buffer)?;
    if filled < buffer.len() {
        let bytes = &buffer[..filled];
        sum.update(bytes);
        let key = sum.finalize().to_vec();
        let bytes = (known != Some(key.as_slice())).then(|| bytes.to_vec());
        return Ok(Loaded::Done(Source { key, bytes }));
    }
    if known.is_none() {
        return Ok(Loaded::Rest(sum, buffer.to_vec(), file));
    }
    // Only the key is needed so far: hash the file in pieces.
    while filled > 0 {
        sum.update(&buffer[..filled]);
        filled = fill(&mut file, buffer)?;
    }
    Ok(Loaded::Done(Source {
        key: sum.finalize().to_vec(),
        bytes: None,
    }))
}

fn finish(loaded: io::Result<Loaded>) -> io::Result<Source> {
    match loaded? {
        Loaded::Done(source) => Ok(source),
        Loaded::Rest(mut sum, mut bytes, mut file) => {
            file.read_to_end(&mut bytes)?;
            sum.update(&bytes);
            Ok(Source {
                key: sum.finalize().to_vec(),
                bytes: Some(bytes),
            })
        }
    }
}

/// Read a whole file and key exactly the bytes returned.
pub(super) fn whole(path: &Path, mut sum: Sha256) -> io::Result<(Vec<u8>, Vec<u8>)> {
    let bytes = fs::read(path)?;
    sum.update(&bytes);
    Ok((sum.finalize().to_vec(), bytes))
}

/// Visit every path in order, reading and hashing ahead on up to eight threads.
/// `plan` gives a path's seeded hasher and, when its contents are only needed
/// after a change, the key it had before.
pub(super) fn files<'k>(
    root: &Path,
    paths: &[String],
    plan: impl Fn(&str) -> (Sha256, Option<&'k [u8]>) + Sync,
    mut visit: impl FnMut(&str, io::Result<Source>) -> Result<()>,
) -> Result<()> {
    let cores = thread::available_parallelism().map_or(1, |n| n.get());
    let threads = if paths.len() < 4 {
        1
    } else {
        cores.min(THREADS).min(paths.len())
    };
    let read = |path: &str, buffer: &mut [u8]| {
        let (sum, known) = plan(path);
        load(&root.join(path), sum, known, buffer)
    };
    thread::scope(|scope| {
        // Slot n takes paths n, n + threads, ... The caller takes slot 0 and any
        // slot whose thread did not start. Returning early drops the receivers,
        // which releases helpers waiting to send.
        let helpers: Vec<_> = (1..threads)
            .map(|slot| {
                let (send, receive) = sync_channel(AHEAD);
                let read = &read;
                let helper = move || {
                    let mut buffer = vec![0; KEEP + 1];
                    for path in paths.iter().skip(slot).step_by(threads) {
                        if send.send(read(path, &mut buffer)).is_err() {
                            break;
                        }
                    }
                };
                let started = thread::Builder::new().spawn_scoped(scope, helper);
                started.is_ok().then_some(receive)
            })
            .collect();
        let mut buffer = vec![0; KEEP + 1];
        for (index, path) in paths.iter().enumerate() {
            let helper = (index % threads)
                .checked_sub(1)
                .and_then(|n| helpers[n].as_ref());
            let loaded = match helper {
                Some(receive) => receive.recv().context("File reader stopped")?,
                None => read(path, &mut buffer),
            };
            visit(path, finish(loaded))?;
        }
        Ok(())
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const PREFIX: usize = 8192;

    fn key(bytes: &[u8]) -> Vec<u8> {
        Sha256::digest(bytes).to_vec()
    }

    fn unknown(_: &str) -> (Sha256, Option<&'static [u8]>) {
        (Sha256::new(), None)
    }

    #[test]
    fn delivers_files_and_errors_in_order_and_stops_on_callback_error() -> Result<()> {
        let root = tempfile::tempdir()?;
        let paths = ["a.sql", "b.sql", "c.sql", "d.sql", "e.sql"].map(str::to_owned);
        for path in [&paths[0], &paths[2], &paths[3], &paths[4]] {
            fs::write(root.path().join(path), path.as_bytes())?;
        }
        fs::write(root.path().join(&paths[3]), vec![7; PREFIX + 1])?;
        fs::write(root.path().join(&paths[4]), vec![6; PREFIX])?;

        let mut seen = Vec::new();
        files(root.path(), &paths, unknown, |path, source| {
            if path == "b.sql" {
                assert_eq!(source.err().unwrap().kind(), io::ErrorKind::NotFound);
            } else {
                let expected = match path {
                    "d.sql" => vec![7; PREFIX + 1],
                    "e.sql" => vec![6; PREFIX],
                    _ => path.as_bytes().to_vec(),
                };
                let source = source?;
                assert_eq!(source.key, key(&expected));
                assert_eq!(source.bytes, Some(expected));
            }
            seen.push(path.to_owned());
            Ok(())
        })?;
        assert_eq!(seen, paths);

        // Enough large files to leave every helper waiting on a full queue.
        fs::write(root.path().join(&paths[0]), vec![5; KEEP + 1])?;
        let many = paths.iter().cycle().take(200).cloned().collect::<Vec<_>>();
        let mut calls = 0;
        let error = files(root.path(), &many, unknown, |_, _| {
            calls += 1;
            anyhow::bail!("stop")
        })
        .unwrap_err();
        assert_eq!(calls, 1);
        assert_eq!(error.to_string(), "stop");
        Ok(())
    }

    #[test]
    fn keys_and_keeps_contents_around_the_size_limit() -> Result<()> {
        let root = tempfile::tempdir()?;
        let sizes = [0, 1, PREFIX, KEEP - 1, KEEP, KEEP + 1, 3 * KEEP + 7];
        // Enough copies that every size also lands in the caller's slot.
        let mut paths = Vec::new();
        let mut contents = Vec::new();
        for (index, size) in sizes.iter().cycle().take(8 * sizes.len()).enumerate() {
            let path = format!("{index:02}.sql");
            let bytes: Vec<u8> = (0..*size).map(|i| (i % 251 + index) as u8).collect();
            fs::write(root.path().join(&path), &bytes)?;
            paths.push(path);
            contents.push(bytes);
        }
        let keys: Vec<_> = contents.iter().map(|bytes| key(bytes)).collect();
        let index = |path: &str| paths.iter().position(|p| p == path).unwrap();

        let mut next = 0;
        files(root.path(), &paths, unknown, |path, source| {
            let source = source?;
            assert_eq!(path, paths[next]);
            assert_eq!(source.key, keys[next]);
            assert_eq!(source.bytes.as_ref(), Some(&contents[next]));
            next += 1;
            Ok(())
        })?;
        assert_eq!(next, paths.len());

        // A matching key needs no contents.
        let known = |path: &str| (Sha256::new(), Some(keys[index(path)].as_slice()));
        files(root.path(), &paths, known, |path, source| {
            let source = source?;
            assert_eq!(source.key, keys[index(path)]);
            assert!(source.bytes.is_none());
            Ok(())
        })?;

        // Change the last byte of every non-empty file without changing its size.
        for (path, bytes) in paths.iter().zip(&mut contents) {
            if let Some(last) = bytes.last_mut() {
                *last ^= 1;
                fs::write(root.path().join(path), bytes)?;
            }
        }
        files(root.path(), &paths, known, |path, source| {
            let at = index(path);
            let source = source?;
            assert_eq!(source.key, key(&contents[at]));
            assert_eq!(source.key != keys[at], !contents[at].is_empty());
            let kept = source.key != keys[at] && contents[at].len() <= KEEP;
            assert_eq!(source.bytes.as_ref(), kept.then_some(&contents[at]));
            Ok(())
        })?;
        Ok(())
    }
}
