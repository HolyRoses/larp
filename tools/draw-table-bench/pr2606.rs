//! Frozen CPU bookkeeping from PR 2606, applied to the same main-base inputs.
//! https://github.com/larpcity/larp/pull/2606
//! Head: 0220a5a4b0ae350231d239735dc80fecce6ef05a.
//!
//! This intentionally keeps that implementation separate from the candidate:
//! fresh twins, reused viewed/kinds, linear first-entry search and empty guards.
//! Only descriptor discovery is replaced by the shared synthetic callback.

use super::{Fixture, INDEX, View, Work, kind};

pub const HEAD: &str = "0220a5a4b0ae350231d239735dc80fecce6ef05a";

pub fn prepare(f: &Fixture, work: &mut Work) -> Vec<(u32, View, View)> {
    let mut twins = Vec::new();
    for &dword in &f.halves {
        let k = dword / 8;
        if let Some((view, twin)) = f.find(k)
            && !twins.iter().any(|w: &(u32, View, View)| w.0 == k)
        {
            twins.push((k, view, twin));
        }
    }
    work.viewed.clear();
    if !f.bytes.is_empty() {
        work.viewed.extend(
            f.bytes
                .iter()
                .filter(|&&k| {
                    let slot = f
                        .slot_bits
                        .get(k as usize / 64)
                        .is_some_and(|w| w & 1 << (k % 64) != 0);
                    (f.every_slot || slot) && f.reads(u32::from(k))
                })
                .filter_map(|&k| {
                    Some((
                        u32::from(k),
                        kind(
                            *f.entries
                                .get(usize::from(*f.at.get(k as usize)?).checked_sub(1)?)?,
                        ),
                    ))
                }),
        );
    }
    work.kinds.clear();
    if !twins.is_empty() {
        work.kinds.extend(twins.iter().map(|(k, ..)| {
            f.entries
                .iter()
                .find(|&&e| e & INDEX == *k)
                .map(|&e| kind(e))
        }));
    }
    twins
}

/// The two bind error exits in the frozen PR return made before rejecting.
#[inline]
pub fn failed_bind<T>(scratch: &mut Vec<T>, made: Vec<T>) -> bool {
    *scratch = made;
    false
}
