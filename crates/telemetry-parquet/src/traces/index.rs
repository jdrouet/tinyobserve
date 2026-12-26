//! The trace index of a file: one little-endian `u64` per row, the hash of the trace id above
//! the row number, sorted. Hashes are even, so the place of one is guessed and never searched.

use std::fs::File;

use parquet::file::reader::ChunkReader;
use tinyobserve_telemetry::Signal;

use crate::{Check, Error, hash};

pub(crate) const KEY: &str = "tinyobserve.traces";
/// Entries of one positioned read of 4 KiB.
const BLOCK: u64 = 512;

pub(crate) fn hash32(trace_id: &[u8]) -> u32 {
    let hash = hash(trace_id);
    let [a, b, c, d, ..] = (hash ^ (hash >> 32))
        .wrapping_mul(0x9e37_79b9_7f4a_7c15)
        .to_be_bytes();
    u32::from_be_bytes([a, b, c, d])
}

pub(crate) fn entry(trace_id: &[u8], row: usize) -> Result<[u8; 8], Error> {
    let row = u32::try_from(row)
        .map_err(|_| Error::Corrupt(Signal::Traces, "too many rows in a file"))?;
    Ok((u64::from(hash32(trace_id)) << 32 | u64::from(row)).to_le_bytes())
}

/// The blob of the entries, sorted in place.
pub(crate) fn blob(mut entries: Vec<[u8; 8]>) -> Vec<u8> {
    entries.sort_unstable_by_key(|entry| u64::from_le_bytes(*entry));
    entries.into_flattened()
}

/// The ascending rows whose trace id has the hash of `trace_id`, from the index of `rows`
/// entries at `offset`.
pub(crate) fn candidates(
    file: &File,
    offset: u64,
    rows: u32,
    trace_id: &[u8],
    check: Check<'_>,
) -> Result<Vec<usize>, Error> {
    let entries = u64::from(rows);
    if entries == 0 {
        return Ok(Vec::new());
    }
    let wanted = u64::from(hash32(trace_id));
    let blocks = entries.div_ceil(BLOCK);
    let load = |block: u64| -> Result<Vec<(u64, u32)>, Error> {
        check()?;
        let count = BLOCK.min(entries - block * BLOCK);
        let length = usize::try_from(count * 8).unwrap_or(usize::MAX);
        let bytes = file.get_bytes(offset + block * BLOCK * 8, length)?;
        let (chunks, _) = bytes.as_chunks::<8>();
        chunks
            .iter()
            .map(|chunk| {
                let entry = u64::from_le_bytes(*chunk);
                let [_, _, _, _, a, b, c, d] = entry.to_be_bytes();
                let row = u32::from_be_bytes([a, b, c, d]);
                if row >= rows {
                    return Err(Error::Corrupt(Signal::Traces, "trace index row"));
                }
                Ok((entry >> 32, row))
            })
            .collect()
    };
    // Below 2^64, as both factors are below 2^32.
    let mut block = ((wanted * entries) >> 32) / BLOCK;
    let mut read = load(block)?;
    while block > 0 && read.first().is_some_and(|&(hash, _)| hash >= wanted) {
        block -= 1;
        read = load(block)?;
    }
    let mut found = Vec::new();
    loop {
        let hits = read.iter().filter(|&&(hash, _)| hash == wanted);
        found.extend(hits.map(|&(_, row)| row as usize));
        block += 1;
        if block == blocks || read.last().is_some_and(|&(hash, _)| hash > wanted) {
            return Ok(found);
        }
        read = load(block)?;
    }
}
