//! `[len][checksum][record]` frames, both integers little-endian.

use std::fs::{File, OpenOptions};
use std::io::{Read, Write};
use std::path::Path;

use prost::Message;

use crate::Error;
use crate::codec::{self, Record};

const HEADER: usize = 4 + 8;

/// Returns once the record is durable, apart from the directory entry of a new file.
pub(crate) fn append(file: &mut File, record: &Record) -> Result<(), Error> {
    let payload = record.encode_to_vec();
    let len = u32::try_from(payload.len()).map_err(|_| Error::Corrupt("WAL record too large"))?;
    let mut frame = Vec::with_capacity(HEADER + payload.len());
    frame.extend(len.to_le_bytes());
    frame.extend(codec::hash(&payload).to_le_bytes());
    frame.extend(payload);
    file.write_all(&frame)?;
    file.sync_data()?;
    Ok(())
}

fn split_frame(bytes: &[u8]) -> Option<(&[u8], &[u8])> {
    let (len, rest) = bytes.split_first_chunk::<4>()?;
    let (checksum, rest) = rest.split_first_chunk::<8>()?;
    let (payload, rest) = rest.split_at_checked(u32::from_le_bytes(*len) as usize)?;
    (codec::hash(payload) == u64::from_le_bytes(*checksum)).then_some((payload, rest))
}

/// Reads every intact record and cuts the file after the last one.
pub(crate) fn replay(path: &Path) -> Result<(File, Vec<Record>), Error> {
    let mut file = OpenOptions::new().read(true).append(true).open(path)?;
    let mut bytes = Vec::new();
    file.read_to_end(&mut bytes)?;
    let mut records = Vec::new();
    let mut tail = bytes.as_slice();
    while let Some((payload, rest)) = split_frame(tail) {
        records.push(Record::decode(payload)?);
        tail = rest;
    }
    file.set_len((bytes.len() - tail.len()) as u64)?;
    // A record whose sync failed must be durable before its retry is answered as a duplicate.
    file.sync_data()?;
    Ok((file, records))
}
