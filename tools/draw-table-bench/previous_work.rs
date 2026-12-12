//! Frozen production helpers from a4f4573e51cd93387a12050143da53f07939bb36.
//! Runtime-only snapshot for within-executable preservation comparisons.
//! CPU bookkeeping for a stage's descriptor lists. Kept independent of
//! D3D12 so the same operations can be tested and benchmarked with owned data.

pub(crate) struct Scratch<V, K> {
    pub twins: Vec<(u32, V, V)>,
    pub viewed: Vec<(u32, K)>,
    pub kinds: Vec<Option<K>>,
}

impl<V, K> Default for Scratch<V, K> {
    fn default() -> Self {
        Self {
            twins: Vec::new(),
            viewed: Vec::new(),
            kinds: Vec::new(),
        }
    }
}

impl<V, K> Scratch<V, K> {
    /// Drop views promptly, including after a failed stage, but keep the room.
    pub fn clear(&mut self) {
        self.twins.clear();
        self.viewed.clear();
        self.kinds.clear();
    }
}

/// A bind rejected before its normal scratch hand-back still keeps the
/// allocation. The caller's next stage clears the returned contents.
#[inline]
pub(crate) fn failed_bind<T>(scratch: &mut Vec<T>, made: Vec<T>) -> bool {
    *scratch = made;
    false
}

/// `at` maps a table slot to its layout entry plus one; zero is a hole.
#[inline]
pub(crate) fn entry_at(entries: &[u32], at: &[u16], slot: u32) -> Option<u32> {
    entries
        .get(usize::from(*at.get(slot as usize)?).checked_sub(1)?)
        .copied()
}

/// Fill a new table's zeroed slot map, retaining last-entry lookup semantics.
#[inline]
pub(crate) fn index_entry(at: &mut [u16], unique: &mut bool, slot: u32, entry: u16) {
    let previous = &mut at[slot as usize];
    *unique &= *previous == 0;
    *previous = entry;
}

pub(crate) fn collect_twins<V>(
    halves: &[u32],
    out: &mut Vec<(u32, V, V)>,
    mut find: impl FnMut(u32) -> Option<(V, V)>,
) {
    out.clear();
    for &dword in halves {
        let slot = dword / 8;
        // Find even a repeated slot: the caller also accounts for its format.
        if let Some((view, twin)) = find(slot)
            && !out.iter().any(|w| w.0 == slot)
        {
            out.push((slot, view, twin));
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub(crate) fn collect_viewed<K>(
    entries: &[u32],
    at: &[u16],
    bytes: &[u16],
    slot_bits: &[u64],
    every_slot: bool,
    reads: impl Fn(u32) -> bool,
    kind: impl Fn(u32) -> K,
    out: &mut Vec<(u32, K)>,
) {
    out.clear();
    out.extend(bytes.iter().filter_map(|&slot| {
        let named = slot_bits
            .get(slot as usize / 64)
            .is_some_and(|w| w & (1 << (slot % 64)) != 0);
        if (every_slot || named) && reads(u32::from(slot)) {
            Some((
                u32::from(slot),
                kind(entry_at(entries, at, u32::from(slot))?),
            ))
        } else {
            None
        }
    }));
}

pub(crate) fn collect_kinds<V, K>(
    entries: &[u32],
    at: &[u16],
    unique_slots: bool,
    twins: &[(u32, V, V)],
    kind: impl Fn(u32) -> K,
    out: &mut Vec<Option<K>>,
) {
    out.clear();
    out.extend(twins.iter().map(|(slot, ..)| {
        let entry = if unique_slots {
            entry_at(entries, at, *slot)
        } else {
            // `at` names the last entry of overlapping layouts. The original
            // kind lookup uses the first, which may have a different class.
            entries
                .iter()
                .copied()
                .find(|entry| entry & 0xffff == *slot)
        };
        entry.map(&kind)
    }));
}
