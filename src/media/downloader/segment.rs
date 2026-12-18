//! Byte-range segmentation helpers for multi-connection HTTP downloads.

use std::ops::RangeInclusive;

/// Minimum content size (2 MiB) before enabling multi-connection Range splitting.
pub(crate) const MIN_SEGMENTED_BYTES: u64 = 2 * 1024 * 1024;
/// Minimum size per individual segment (512 KiB).
pub(crate) const MIN_CHUNK_BYTES: u64 = 512 * 1024;
/// Maximum allowed parallel connections for a single file.
pub(crate) const MAX_CONNECTIONS: usize = 16;
/// Maximum allowed parallel files in `download_all`.
pub(crate) const MAX_CONCURRENCY: usize = 16;

/// Splits `total_bytes` into contiguous inclusive byte ranges for parallel Range fetches.
///
/// Returns `None` when single-stream download is more appropriate (small file,
/// `connections <= 1`, or encrypted stream requiring sequential prefix decryption).
pub(crate) fn plan_byte_ranges(
    total_bytes: u64,
    connections: usize,
    is_encrypted: bool,
) -> Option<Vec<RangeInclusive<u64>>> {
    if is_encrypted || connections <= 1 || total_bytes < MIN_SEGMENTED_BYTES {
        return None;
    }
    let max_by_size = (total_bytes / MIN_CHUNK_BYTES) as usize;
    let count = connections.clamp(1, MAX_CONNECTIONS).min(max_by_size);
    if count <= 1 {
        return None;
    }

    let base = total_bytes / (count as u64);
    let remainder = total_bytes % (count as u64);
    let mut ranges = Vec::with_capacity(count);
    let mut cursor = 0_u64;
    for idx in 0..count {
        let extra = u64::from((idx as u64) < remainder);
        let len = base + extra;
        let end = cursor + len - 1;
        ranges.push(cursor..=end);
        cursor = end + 1;
    }
    debug_assert_eq!(cursor, total_bytes);
    Some(ranges)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn disables_segmentation_for_encrypted_small_or_single_connection() {
        assert!(plan_byte_ranges(10 * 1024 * 1024, 4, true).is_none());
        assert!(plan_byte_ranges(10 * 1024 * 1024, 1, false).is_none());
        assert!(plan_byte_ranges(1024 * 1024, 4, false).is_none());
    }

    #[test]
    fn splits_large_file_into_contiguous_covering_ranges() {
        let total = 10_000_003_u64;
        let ranges = plan_byte_ranges(total, 4, false).expect("4 segments");
        assert_eq!(ranges.len(), 4);
        assert_eq!(*ranges[0].start(), 0);
        assert_eq!(*ranges.last().unwrap().end(), total - 1);
        for pair in ranges.windows(2) {
            assert_eq!(*pair[0].end() + 1, *pair[1].start());
        }
        let covered: u64 = ranges.iter().map(|r| *r.end() - *r.start() + 1).sum();
        assert_eq!(covered, total);
    }
}
