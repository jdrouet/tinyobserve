//! `[len][checksum][record]` frames, both integers little-endian.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use prost::Message;
use tinyobserve_telemetry::Signal;

use crate::{Error, Fault, hash};

const HEADER: usize = 4 + 8;

/// Returns once the record is durable, apart from the directory entry of a new file. A record
/// that may not be durable is cut off, or a replay would answer its retry as a duplicate.
pub(crate) fn append(
    file: &mut File,
    record: &impl Message,
    fault: Fault,
    signal: Signal,
) -> Result<(), Error> {
    let payload = record.encode_to_vec();
    let len =
        u32::try_from(payload.len()).map_err(|_| Error::Corrupt(signal, "WAL record too large"))?;
    let mut frame = Vec::with_capacity(HEADER + payload.len());
    frame.extend(len.to_le_bytes());
    frame.extend(hash(&payload).to_le_bytes());
    frame.extend(payload);
    let before = file.metadata()?.len();
    let sync = |file: &File| fault().and_then(|()| file.sync_data());
    let written = file.write_all(&frame).and_then(|()| sync(file));
    if written.is_err()
        && let Err(err) = file.set_len(before).and_then(|()| sync(file))
    {
        eprintln!("could not cut the WAL after a failed write: {err}");
    }
    Ok(written?)
}

fn split_frame(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (len, rest) = bytes.split_first_chunk::<4>()?;
    let (checksum, rest) = rest.split_first_chunk::<8>()?;
    let (payload, rest) = rest.split_at_checked(u32::from_le_bytes(*len) as usize)?;
    (hash(payload) == u64::from_le_bytes(*checksum)).then_some((payload, rest))
}

/// Reads every intact record and cuts the file after the last one.
pub(crate) fn replay<R: Message + Default>(path: &Path) -> Result<(File, Vec<R>), Error> {
    let mut file = OpenOptions::new().read(true).append(true).open(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let mut records = Vec::new();
    let mut tail = bytes.as_slice();
    while let Some((payload, rest)) = split_frame(tail) {
        records.push(R::decode(payload)?);
        tail = rest;
    }
    if !tail.is_empty() {
        // A torn last record, or a damaged one with the records after it.
        eprintln!(
            "cut {} bytes after the last intact record of {}",
            tail.len(),
            path.display()
        );
    }
    file.set_len((bytes.len() - tail.len()) as u64)?;
    // A record whose sync failed must be durable before its retry is answered as a duplicate.
    file.sync_data()?;
    Ok((file, records))
}
