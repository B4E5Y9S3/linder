// SPDX-License-Identifier: GPL-3.0-or-later
//! Small helpers for structured logging.
//!
//! Operation ids let one listing, preview or file operation be followed through
//! interleaved async logs. Privacy rule: file paths and names are logged only at
//! `debug`/`trace`, never at `info` or above.

use std::sync::atomic::{AtomicU64, Ordering};

static NEXT_OP_ID: AtomicU64 = AtomicU64::new(1);

/// Returns a process-unique, monotonically increasing operation id.
pub fn next_op_id() -> u64 {
    NEXT_OP_ID.fetch_add(1, Ordering::Relaxed)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_are_unique_and_increasing() {
        let a = next_op_id();
        let b = next_op_id();
        assert!(b > a);
    }
}
