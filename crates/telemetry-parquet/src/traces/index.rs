//! The trace index of a file: one little-endian `u64` per row, the hash of the trace id above
//! the row number, sorted. Hashes are even, so a search starts at the guessed place of one, and
//! a trace of many rows moves the others away from theirs.

use std::fs::File;

use parquet::file::reader::ChunkReader;
use tinyobserve_telemetry::Signal;

use crate::{Check, Error, hash};

pub(crate) const KEY: &str = "tinyobserve.traces";
/// Entries of one positioned read of 4 KiB.
const BLOCK: u64 = 512;
/// Bytes a read counts for in the budget, at least.
const LEAST_CHARGE: usize = 1024;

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
/// entries at `offset`. Adds the bytes read to `examined`.
pub(crate) fn candidates(
    file: &File,
    offset: u64,
    rows: u32,
    trace_id: &[u8],
    examined: &mut usize,
    check: Check<'_>,
) -> Result<Vec<usize>, Error> {
    let entries = u64::from(rows);
    if entries == 0 {
        return Ok(Vec::new());
    }
    let wanted = u64::from(hash32(trace_id));
    let blocks = entries.div_ceil(BLOCK);
    let mut load = |block: u64| -> Result<Vec<(u64, u32)>, Error> {
        check()?;
        let count = BLOCK.min(entries - block * BLOCK);
        let length = usize::try_from(count * 8).unwrap_or(usize::MAX);
        // A small read costs about as much as a full one.
        *examined += length.max(LEAST_CHARGE);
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
    // The first block that ends at or above the hash is between these.
    let last = blocks - 1;
    let (mut low, mut high, mut step) = (0, last, 1);
    loop {
        if read.first().is_some_and(|&(hash, _)| hash < wanted) {
            low = block;
        }
        if read.last().is_some_and(|&(hash, _)| hash >= wanted) {
            high = block;
        } else {
            low = last.min(block + 1);
        }
        if low >= high {
            break;
        }
        block = if low > 0 && high < last {
            u64::midpoint(low, high)
        } else if high < last {
            high.saturating_sub(step)
        } else {
            (high - 1).min(low + step - 1)
        };
        step *= 2;
        read = load(block)?;
    }
    if block != low {
        block = low;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::tests::temp_dir;

    #[test]
    fn a_trace_of_many_rows_does_not_slow_the_search_of_others() {
        let dir = temp_dir("traces_index");
        let id = |n: u32| n.to_be_bytes();
        let hash = |n: &u32| hash32(&id(*n));
        let middle = (0..3000).min_by_key(|n| hash(n).abs_diff(u32::MAX / 2));
        let heavies = [
            (0..3000).min_by_key(hash),
            middle,
            (0..3000).max_by_key(hash),
        ];
        for heavy in heavies.map(Option::unwrap) {
            let traces: Vec<u32> = (0..3000)
                .chain(std::iter::repeat_n(heavy, 200_000))
                .collect();
            let entries = traces.iter().enumerate();
            let entries = entries.map(|(row, &n)| entry(&id(n), row).unwrap());
            let path = dir.0.join("index");
            std::fs::write(&path, blob(entries.collect())).unwrap();
            let file = File::open(&path).unwrap();
            let rows = u32::try_from(traces.len()).unwrap();
            for n in (0..3100).filter(|&n| n != heavy) {
                let mut examined = 0;
                let found = candidates(&file, 0, rows, &id(n), &mut examined, &|| Ok(())).unwrap();
                let own = (n < 3000).then_some(n as usize);
                assert_eq!(found, Vec::from_iter(own), "{heavy} {n}");
                assert!(examined <= 20 * 4096, "{heavy} {n}: {examined}");
            }
        }
    }
}
