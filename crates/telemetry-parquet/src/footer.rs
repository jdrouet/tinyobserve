//! The footer every segment and day file has: blobs located by `offset:length` entries, the
//! Batch keys among them, and what a merged file replaces.

use std::fs::File;
use std::path::Path;

use parquet::file::metadata::{KeyValue, ParquetMetaData};
use parquet::file::reader::{ChunkReader, FileReader, SerializedFileReader};
use parquet::file::writer::SerializedFileWriter;
use prost::Message;
use prost::bytes::Bytes;
use tinyobserve_telemetry::{DayIdentity, Signal};

use crate::Error;

pub(crate) const BATCH_KEYS_KEY: &str = "tinyobserve.keys";
/// The highest sequence number a file knows of.
pub(crate) const SEQUENCE_KEY: &str = "tinyobserve.seq";
/// The highest segment number a day file holds.
const THROUGH_KEY: &str = "tinyobserve.through";
/// The lowest segment number a merged segment holds. The highest is its own.
const FROM_KEY: &str = "tinyobserve.from";
/// The converted `SQLite` day that a day file holds, as
/// `<rows>:<oldest>:<newest>:<batch keys>`.
const CONVERTED_KEY: &str = "tinyobserve.converted";

/// The segments that a merged file replaces. Those still on disk are stale.
#[derive(Clone, Copy)]
pub enum Merged {
    /// A day file.
    Through(Compacted),
    /// A segment, with those from this number to its own.
    From(u64),
}

/// What a day file says it holds.
#[derive(Clone, Copy)]
pub struct Compacted {
    /// Its segments up to this number.
    pub(crate) through: u64,
    /// The converted `SQLite` day, if it was converted.
    pub(crate) converted: Option<DayIdentity>,
}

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
    merged: Option<Merged>,
) -> Result<File, Error> {
    for (name, blob) in blobs {
        let location = format!("{}:{}", file.bytes_written(), blob.len());
        file.write_all(&blob)?;
        file.append_key_value_metadata(KeyValue::new(name.to_string(), location));
    }
    if let Some(merged) = merged {
        let (name, n, converted) = match merged {
            Merged::Through(day) => (THROUGH_KEY, day.through, day.converted),
            Merged::From(n) => (FROM_KEY, n, None),
        };
        file.append_key_value_metadata(KeyValue::new(name.to_string(), n.to_string()));
        if let Some(day) = converted {
            let value = format!(
                "{}:{}:{}:{}",
                day.rows, day.oldest_unix_nano, day.newest_unix_nano, day.batch_keys
            );
            let entry = KeyValue::new(CONVERTED_KEY.to_string(), value);
            file.append_key_value_metadata(entry);
        }
    }
    Ok(file.into_inner()?)
}

fn entry<'a>(metadata: &'a ParquetMetaData, name: &str) -> Option<&'a str> {
    let entries = metadata.file_metadata().key_value_metadata()?;
    let entry = entries.iter().find(|entry| entry.key == name)?;
    // Without a value the entry is damaged, not absent: an empty one fails every parser.
    Some(entry.value.as_deref().unwrap_or_default())
}

fn identity(entry: &str) -> Option<DayIdentity> {
    let mut numbers = entry.split(':').map(|number| number.parse().ok());
    let day = DayIdentity {
        rows: numbers.next()??,
        oldest_unix_nano: numbers.next()??,
        newest_unix_nano: numbers.next()??,
        batch_keys: numbers.next()??,
    };
    numbers.next().is_none().then_some(day)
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

/// The Batch keys of a file, and what it replaces.
pub(crate) fn keys_and_merged(
    metadata: &ParquetMetaData,
    file: &File,
    signal: Signal,
) -> Result<(Vec<u64>, Option<Merged>), Error> {
    let number = |name| {
        entry(metadata, name)
            .map(|n| {
                n.parse()
                    .map_err(|_| Error::Corrupt(signal, "footer metadata"))
            })
            .transpose()
    };
    let merged = match number(THROUGH_KEY)? {
        Some(through) => Some(Merged::Through(Compacted {
            through,
            converted: entry(metadata, CONVERTED_KEY)
                .map(|day| identity(day).ok_or(Error::Corrupt(signal, "footer metadata")))
                .transpose()?,
        })),
        None => number(FROM_KEY)?.map(Merged::From),
    };
    let keys = embedded::<Keys>(metadata, file, BATCH_KEYS_KEY, signal)?.keys;
    Ok((keys, merged))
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

pub(crate) fn rows(path: &Path) -> Result<u64, Error> {
    let reader = SerializedFileReader::new(File::open(path)?)?;
    Ok(reader.metadata().file_metadata().num_rows().cast_unsigned())
}
