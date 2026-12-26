//! The footer every segment and day file has: blobs located by `offset:length` entries, the
//! Batch keys among them, and the `through` of a compacted day.

use std::fs::File;

use parquet::file::metadata::{KeyValue, ParquetMetaData};
use parquet::file::reader::ChunkReader;
use parquet::file::writer::SerializedFileWriter;
use prost::Message;
use prost::bytes::Bytes;
use tinyobserve_telemetry::Signal;

use crate::Error;

pub(crate) const BATCH_KEYS_KEY: &str = "tinyobserve.keys";
/// The highest sequence number a file knows of.
pub(crate) const SEQUENCE_KEY: &str = "tinyobserve.seq";
/// The highest segment number a compacted day holds.
const THROUGH_KEY: &str = "tinyobserve.through";

#[derive(Clone, PartialEq, Message)]
struct Keys {
    #[prost(fixed64, repeated, tag = "1")]
    keys: Vec<u64>,
}

/// The blob of the `BATCH_KEYS_KEY` entry.
pub(crate) fn keys(keys: Vec<u64>) -> Vec<u8> {
    Keys { keys }.encode_to_vec()
}

/// Writes the blobs after the rows, and returns the file for the caller to sync.
pub(crate) fn finish<const N: usize>(
    mut file: SerializedFileWriter<File>,
    blobs: [(&str, Vec<u8>); N],
    through: Option<u64>,
) -> Result<File, Error> {
    for (name, blob) in blobs {
        let location = format!("{}:{}", file.bytes_written(), blob.len());
        file.write_all(&blob)?;
        file.append_key_value_metadata(KeyValue::new(name.to_string(), location));
    }
    if let Some(through) = through {
        let entry = KeyValue::new(THROUGH_KEY.to_string(), through.to_string());
        file.append_key_value_metadata(entry);
    }
    Ok(file.into_inner()?)
}

fn entry<'a>(metadata: &'a ParquetMetaData, name: &str) -> Option<&'a str> {
    let entries = metadata.file_metadata().key_value_metadata()?;
    entries
        .iter()
        .find(|entry| entry.key == name)?
        .value
        .as_deref()
}

/// The offset and length of the blob that the footer entry `name` points to.
pub(crate) fn location(
    metadata: &ParquetMetaData,
    name: &str,
    signal: Signal,
) -> Result<(u64, usize), Error> {
    entry(metadata, name)
        .and_then(|location| location.split_once(':'))
        .and_then(|(offset, length)| Some((offset.parse().ok()?, length.parse().ok()?)))
        .ok_or(Error::Corrupt(signal, "footer metadata"))
}

pub(crate) fn blob(
    metadata: &ParquetMetaData,
    file: &File,
    name: &str,
    signal: Signal,
) -> Result<Bytes, Error> {
    let (offset, length) = location(metadata, name, signal)?;
    Ok(file.get_bytes(offset, length)?)
}

/// The blob that the footer entry `name` points to, decoded.
pub(crate) fn embedded<M: Message + Default>(
    metadata: &ParquetMetaData,
    file: &File,
    name: &str,
    signal: Signal,
) -> Result<M, Error> {
    Ok(M::decode(blob(metadata, file, name, signal)?)?)
}

/// The Batch keys of a file, and for a compacted day its `through`.
pub(crate) fn keys_and_through(
    metadata: &ParquetMetaData,
    file: &File,
    signal: Signal,
) -> Result<(Vec<u64>, Option<u64>), Error> {
    let through = entry(metadata, THROUGH_KEY)
        .map(|n| {
            n.parse()
                .map_err(|_| Error::Corrupt(signal, "footer metadata"))
        })
        .transpose()?;
    let keys = embedded::<Keys>(metadata, file, BATCH_KEYS_KEY, signal)?.keys;
    Ok((keys, through))
}

pub(crate) fn sequence(
    metadata: &ParquetMetaData,
    file: &File,
    signal: Signal,
) -> Result<u64, Error> {
    let sequence = blob(metadata, file, SEQUENCE_KEY, signal)?;
    let sequence = <[u8; 8]>::try_from(sequence.as_ref())
        .map_err(|_| Error::Corrupt(signal, "sequence number"))?;
    Ok(u64::from_le_bytes(sequence))
}
