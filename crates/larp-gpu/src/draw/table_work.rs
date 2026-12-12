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

impl<V, K: Copy> Scratch<V, K> {
    /// Drop the owned views on every exit. Copy-only metadata is overwritten
    /// by its collector when next used; it cannot keep a resource alive.
    pub fn finish(&mut self) {
        self.twins.clear();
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

/// Fill a new table's zeroed slot map, retaining last-entry semantics.
/// `overlaps` ORs the previous one-based markers: zero means no duplicate.
#[inline]
pub(crate) fn index_entry(at: &mut [u16], overlaps: &mut u16, slot: u32, entry: u16) {
    let previous = &mut at[slot as usize];
    *overlaps |= *previous;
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
    if bytes.is_empty() {
        return;
    }
    out.extend(
        bytes
            .iter()
            .filter(|&&slot| {
                let named = slot_bits
                    .get(slot as usize / 64)
                    .is_some_and(|w| w & (1 << (slot % 64)) != 0);
                (every_slot || named) && reads(u32::from(slot))
            })
            .filter_map(|&slot| {
                Some((
                    u32::from(slot),
                    kind(entry_at(entries, at, u32::from(slot))?),
                ))
            }),
    );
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
    if twins.is_empty() {
        return;
    }
    if unique_slots {
        out.extend(
            twins
                .iter()
                .map(|(slot, ..)| entry_at(entries, at, *slot).map(&kind)),
        );
    } else {
        // Choose the search once per table. `at` keeps the last overlapping
        // entry, but kind lookup must retain the original first-entry rule.
        out.extend(twins.iter().map(|(slot, ..)| {
            entries
                .iter()
                .find(|&&entry| entry & 0xffff == *slot)
                .map(|&entry| kind(entry))
        }));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn failed_table_bind_keeps_the_sentinel_buffer_for_retry() {
        let mut scratch = Vec::<(u8, u32)>::with_capacity(64);
        let (pointer, capacity) = (scratch.as_ptr(), scratch.capacity());
        let mut made = std::mem::take(&mut scratch);
        // table_lists failed: bind replaces partial results with its sentinel.
        made.extend([(2, 128), (4, 256)]);
        made.clear();
        made.push((0, u32::MAX));
        assert!(!failed_bind(&mut scratch, made));
        assert_eq!(scratch.as_ptr(), pointer);
        assert_eq!(scratch.capacity(), capacity);
        assert_eq!(scratch, [(0, u32::MAX)]);
        let mut retry = std::mem::take(&mut scratch);
        retry.clear();
        retry.push((6, 512));
        assert_eq!(retry.as_ptr(), pointer);
        assert_eq!(retry.capacity(), capacity);
        assert_eq!(retry, [(6, 512)]);
    }

    #[test]
    fn failed_memory_bind_keeps_completed_table_offsets_for_retry() {
        let mut scratch = Vec::<(u8, u32)>::with_capacity(64);
        let (pointer, capacity) = (scratch.as_ptr(), scratch.capacity());
        for _ in 0..3 {
            let mut made = std::mem::take(&mut scratch);
            made.clear();
            // Tables succeeded; the later memory_ready operation failed.
            made.extend([(2, 128), (4, 256)]);
            assert!(!failed_bind(&mut scratch, made));
            assert_eq!(scratch.as_ptr(), pointer);
            assert_eq!(scratch.capacity(), capacity);
            assert_eq!(scratch, [(2, 128), (4, 256)]);
        }
    }

    #[test]
    fn lookup_handles_sparse_layout_and_all_entry_flags() {
        let entries = [0xf123_0007, 0x8321_0002, 0x4567_0009];
        let at = [0, 0, 2, 0, 0, 0, 0, 1, 0, 3];
        for slot in 0..12 {
            assert_eq!(
                entry_at(&entries, &at, slot),
                entries.iter().copied().find(|e| e & 0xffff == slot)
            );
        }
        assert_eq!(entry_at(&entries, &[4], 0), None);
        assert_eq!(entry_at(&entries, &[], u32::MAX), None);
    }

    #[test]
    fn collection_preserves_order_missing_slots_and_view_filters() {
        let entries = [0x10007, 0x20002];
        let at = [0, 0, 2, 0, 0, 0, 0, 1];
        let mut work = Scratch::default();
        let mut looked = Vec::new();
        collect_twins(&[56, 16, 57, 24, 72], &mut work.twins, |k| {
            looked.push(k);
            (k != 3).then_some((k + 10, k + 20))
        });
        assert_eq!(looked, [7, 2, 7, 3, 9]);
        assert_eq!(work.twins, [(7, 17, 27), (2, 12, 22), (9, 19, 29)]);
        collect_kinds(
            &entries,
            &at,
            true,
            &work.twins,
            |e| e >> 16,
            &mut work.kinds,
        );
        assert_eq!(work.kinds, [Some(1), Some(2), None]);
        collect_viewed(
            &entries,
            &at,
            &[7, 2, 3, 9],
            &[1 << 7],
            false,
            |_| true,
            |e| e >> 16,
            &mut work.viewed,
        );
        assert_eq!(work.viewed, [(7, 1)]);
        collect_viewed(
            &entries,
            &at,
            &[7, 2, 3, 9],
            &[],
            true,
            |k| k != 7,
            |e| e >> 16,
            &mut work.viewed,
        );
        assert_eq!(work.viewed, [(2, 2)]);
    }

    #[test]
    fn overlapping_classes_keep_the_first_kind_but_viewed_uses_the_last() {
        let entries = [0x10002, 0x20002];
        let mut at = [0; 3];
        let mut overlaps = 0;
        index_entry(&mut at, &mut overlaps, 2, 1);
        assert_eq!(overlaps, 0);
        index_entry(&mut at, &mut overlaps, 2, 2);
        assert_ne!(overlaps, 0);
        assert_eq!(at, [0, 0, 2]);
        index_entry(&mut at, &mut overlaps, 0, 3);
        assert_ne!(
            overlaps, 0,
            "a later distinct slot must not forget an overlap"
        );
        let mut work = Scratch::default();
        work.twins.push((2, (), ()));
        collect_kinds(
            &entries,
            &at,
            false,
            &work.twins,
            |e| e >> 16,
            &mut work.kinds,
        );
        collect_viewed(
            &entries,
            &at,
            &[2],
            &[],
            true,
            |_| true,
            |e| e >> 16,
            &mut work.viewed,
        );
        assert_eq!(work.kinds, [Some(1)]);
        assert_eq!(work.viewed, [(2, 2)]);
    }

    #[test]
    fn scratch_drops_resource_references_and_keeps_capacity_on_failure() {
        use std::rc::Rc;
        let resource = Rc::new(());
        let mut work = Scratch::<Rc<()>, u32>::default();
        let mut fail_stage = || -> Option<()> {
            collect_twins(&[0, 8], &mut work.twins, |_| {
                Some((resource.clone(), resource.clone()))
            });
            work.viewed.push((0, 1));
            work.kinds.push(Some(1));
            None
        };
        assert_eq!(fail_stage(), None);
        assert_eq!(Rc::strong_count(&resource), 5);
        let capacities = (
            work.twins.capacity(),
            work.viewed.capacity(),
            work.kinds.capacity(),
        );
        work.finish();
        assert_eq!(Rc::strong_count(&resource), 1);
        assert!(work.twins.is_empty());
        assert_eq!(
            capacities,
            (
                work.twins.capacity(),
                work.viewed.capacity(),
                work.kinds.capacity()
            )
        );
        collect_twins(&[], &mut work.twins, |_| unreachable!());
        collect_kinds(&[], &[], true, &work.twins, |e| e, &mut work.kinds);
        collect_viewed(
            &[],
            &[],
            &[],
            &[],
            false,
            |_| unreachable!(),
            |e| e,
            &mut work.viewed,
        );
        assert!(work.twins.is_empty() && work.viewed.is_empty() && work.kinds.is_empty());
    }

    #[test]
    fn finish_drops_views_and_collectors_replace_retained_copy_metadata() {
        use std::rc::Rc;
        let view = Rc::new(());
        let mut work = Scratch::<Rc<()>, u32>::default();
        for _ in 0..3 {
            collect_twins(&[0, 8], &mut work.twins, |_| {
                Some((view.clone(), view.clone()))
            });
            work.viewed.push((7, 99));
            work.kinds.push(Some(99));
            let capacities = (
                work.twins.capacity(),
                work.viewed.capacity(),
                work.kinds.capacity(),
            );
            assert_eq!(Rc::strong_count(&view), 5);
            work.finish();
            assert_eq!(Rc::strong_count(&view), 1);
            assert!(work.twins.is_empty());
            assert_eq!(
                capacities,
                (
                    work.twins.capacity(),
                    work.viewed.capacity(),
                    work.kinds.capacity()
                )
            );
            collect_viewed(
                &[],
                &[],
                &[],
                &[],
                false,
                |_| unreachable!(),
                |e| e,
                &mut work.viewed,
            );
            collect_kinds(&[], &[], true, &work.twins, |e| e, &mut work.kinds);
            assert!(work.viewed.is_empty() && work.kinds.is_empty());
        }
    }
}
