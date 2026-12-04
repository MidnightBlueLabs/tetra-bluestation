//! [`SsiSet`], a compact set of 24-bit SSIs stored as merged ranges, and [`deserialize_ssiset`]
//! for reading such sets from config files.

/// Highest valid SSI value (SSIs are 24-bit)
pub const MAX_SSI: u32 = 0xFF_FFFF;

/// Inclusive SSI range that is inverted or exceeds [`MAX_SSI`]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct InvalidSsiRange {
    pub start: u32,
    pub end: u32,
}

impl std::fmt::Display for InvalidSsiRange {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.start == self.end {
            write!(f, "invalid SSI {}", self.start)
        } else {
            write!(f, "invalid SSI range [{}, {}]", self.start, self.end)
        }
    }
}

impl std::error::Error for InvalidSsiRange {}

/// Set of 24-bit SSIs, stored as a sorted list of disjoint, non-adjacent inclusive ranges.
/// Single SSIs are ranges of length one; adjacent/overlapping inserts are coalesced.
/// Lookups are O(log n) binary searches over the ranges.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SsiSet {
    ranges: Vec<(u32, u32)>,
}

impl SsiSet {
    pub fn new() -> Self {
        Self::default()
    }

    /// Set containing every valid SSI (`0..=MAX_SSI`)
    pub fn all() -> Self {
        Self {
            ranges: vec![(0, MAX_SSI)],
        }
    }

    /// Builds a set from inclusive `(start, end)` ranges; overlapping or adjacent ranges are merged
    pub fn from_ranges(ranges: impl IntoIterator<Item = (u32, u32)>) -> Self {
        let mut s = Self::new();
        s.insert_ranges(ranges);
        s
    }

    /// Like [`SsiSet::from_ranges`], but returns the first invalid range instead of panicking.
    /// Use this for untrusted input such as config files or network peers.
    pub fn try_from_ranges(ranges: impl IntoIterator<Item = (u32, u32)>) -> Result<Self, InvalidSsiRange> {
        let ranges: Vec<(u32, u32)> = ranges.into_iter().collect();
        if let Some(&(start, end)) = ranges.iter().find(|(s, e)| s > e || *e > MAX_SSI) {
            return Err(InvalidSsiRange { start, end });
        }
        Ok(Self::from_ranges(ranges))
    }

    pub fn insert(&mut self, ssi: u32) {
        self.insert_range(ssi, ssi);
    }

    /// Inserts all SSIs in `start..=end`
    pub fn insert_range(&mut self, start: u32, end: u32) {
        assert!(start <= end, "Invalid SSI range: {}..={}", start, end);
        assert!(end <= MAX_SSI, "SSI out of 24-bit range: {}", end);

        // Ranges in [lo, hi) overlap or touch the new range and get merged into it
        let lo = self.ranges.partition_point(|r| r.1 + 1 < start);
        let hi = self.ranges.partition_point(|r| r.0 <= end + 1);

        if lo == hi {
            self.ranges.insert(lo, (start, end));
        } else {
            let merged = (start.min(self.ranges[lo].0), end.max(self.ranges[hi - 1].1));
            self.ranges[lo] = merged;
            self.ranges.drain(lo + 1..hi);
        }
    }

    /// Inserts multiple inclusive `(start, end)` ranges
    pub fn insert_ranges(&mut self, ranges: impl IntoIterator<Item = (u32, u32)>) {
        for (start, end) in ranges {
            assert!(start <= end, "Invalid SSI range: {}..={}", start, end);
            assert!(end <= MAX_SSI, "SSI out of 24-bit range: {}", end);
            self.ranges.push((start, end));
        }
        if !self.ranges.is_empty() {
            self.normalize();
        }
    }

    /// Inserts all SSIs from the given list
    pub fn insert_list(&mut self, ssis: impl IntoIterator<Item = u32>) {
        let mut ssis: Vec<u32> = ssis.into_iter().collect();
        if ssis.is_empty() {
            return;
        }
        ssis.sort_unstable();
        assert!(
            *ssis.last().unwrap() <= MAX_SSI,
            "SSI out of 24-bit range: {}",
            ssis.last().unwrap()
        );

        self.ranges.reserve(ssis.len());
        let mut run = (ssis[0], ssis[0]);
        for &ssi in &ssis[1..] {
            if ssi <= run.1 + 1 {
                run.1 = run.1.max(ssi);
            } else {
                self.ranges.push(run);
                run = (ssi, ssi);
            }
        }
        self.ranges.push(run);
        self.normalize();
    }

    pub fn remove(&mut self, ssi: u32) {
        self.remove_range(ssi, ssi);
    }

    /// Removes all SSIs in `start..=end`; SSIs not in the set are ignored
    pub fn remove_range(&mut self, start: u32, end: u32) {
        assert!(start <= end, "Invalid SSI range: {}..={}", start, end);
        assert!(end <= MAX_SSI, "SSI out of 24-bit range: {}", end);

        // Ranges in [lo, hi) overlap the removed range; only the first and last can leave remainders
        let lo = self.ranges.partition_point(|r| r.1 < start);
        let hi = self.ranges.partition_point(|r| r.0 <= end);
        if lo >= hi {
            return;
        }

        let mut keep = Vec::with_capacity(2);
        if self.ranges[lo].0 < start {
            keep.push((self.ranges[lo].0, start - 1));
        }
        if self.ranges[hi - 1].1 > end {
            keep.push((end + 1, self.ranges[hi - 1].1));
        }
        self.ranges.splice(lo..hi, keep);
    }

    /// Removes multiple inclusive `(start, end)` ranges
    pub fn remove_ranges(&mut self, ranges: impl IntoIterator<Item = (u32, u32)>) {
        for (start, end) in ranges {
            self.remove_range(start, end);
        }
    }

    /// Removes all SSIs from the given list
    pub fn remove_list(&mut self, ssis: impl IntoIterator<Item = u32>) {
        for ssi in ssis {
            self.remove(ssi);
        }
    }

    pub fn contains(&self, ssi: u32) -> bool {
        let i = self.ranges.partition_point(|r| r.1 < ssi);
        i < self.ranges.len() && self.ranges[i].0 <= ssi
    }

    pub fn is_empty(&self) -> bool {
        self.ranges.is_empty()
    }

    /// Sorted, disjoint, non-adjacent inclusive `(start, end)` ranges
    pub fn ranges(&self) -> &[(u32, u32)] {
        &self.ranges
    }

    /// Restores the invariant after unsorted ranges were appended
    fn normalize(&mut self) {
        self.ranges.sort_unstable_by_key(|r| r.0);
        let mut w = 0;
        for r in 1..self.ranges.len() {
            let cur = self.ranges[r];
            if cur.0 <= self.ranges[w].1 + 1 {
                self.ranges[w].1 = self.ranges[w].1.max(cur.1);
            } else {
                w += 1;
                self.ranges[w] = cur;
            }
        }
        self.ranges.truncate(w + 1);
        self.ranges.shrink_to_fit();
    }
}

/// Serde `deserialize_with` helper for config files. Accepts `"all"`, or a list whose elements
/// are either a single SSI or an inclusive `[start, end]` range.
pub fn deserialize_ssiset<'de, D: serde::Deserializer<'de>>(d: D) -> Result<SsiSet, D::Error> {
    use serde::de::{SeqAccess, Unexpected, Visitor};

    struct SetVisitor;

    impl<'de> Visitor<'de> for SetVisitor {
        type Value = SsiSet;

        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("\"all\", or a list of SSIs and/or [start, end] ranges")
        }

        fn visit_str<E: serde::de::Error>(self, v: &str) -> Result<SsiSet, E> {
            match v {
                "all" => Ok(SsiSet::all()),
                _ => Err(E::invalid_value(Unexpected::Str(v), &self)),
            }
        }

        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<SsiSet, A::Error> {
            let mut ranges = Vec::new();
            while let Some(entry) = seq.next_element::<SetEntry>()? {
                ranges.push(match entry {
                    SetEntry::Ssi(ssi) => (ssi, ssi),
                    SetEntry::Range(start, end) => (start, end),
                });
            }
            SsiSet::try_from_ranges(ranges).map_err(serde::de::Error::custom)
        }
    }

    d.deserialize_any(SetVisitor)
}

/// One element of an SSI set list.
enum SetEntry {
    Ssi(u32),
    Range(u32, u32),
}

impl<'de> serde::Deserialize<'de> for SetEntry {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        use serde::de::{SeqAccess, Unexpected, Visitor};

        struct EntryVisitor;

        impl<'de> Visitor<'de> for EntryVisitor {
            type Value = SetEntry;

            fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
                f.write_str("an SSI or a [start, end] range")
            }

            fn visit_i64<E: serde::de::Error>(self, v: i64) -> Result<SetEntry, E> {
                u32::try_from(v)
                    .map(SetEntry::Ssi)
                    .map_err(|_| E::invalid_value(Unexpected::Signed(v), &self))
            }

            fn visit_u64<E: serde::de::Error>(self, v: u64) -> Result<SetEntry, E> {
                u32::try_from(v)
                    .map(SetEntry::Ssi)
                    .map_err(|_| E::invalid_value(Unexpected::Unsigned(v), &self))
            }

            fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<SetEntry, A::Error> {
                let start = seq.next_element()?.ok_or_else(|| serde::de::Error::invalid_length(0, &self))?;
                let end = seq.next_element()?.ok_or_else(|| serde::de::Error::invalid_length(1, &self))?;
                if seq.next_element::<serde::de::IgnoredAny>()?.is_some() {
                    return Err(serde::de::Error::invalid_length(3, &self));
                }
                Ok(SetEntry::Range(start, end))
            }
        }

        d.deserialize_any(EntryVisitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_basic_usage() {
        let mut s = SsiSet::new();
        s.insert(123);
        s.insert_range(10, 20);
        s.insert_list([2, 3, 4, 5]);

        assert!(!s.contains(122));
        assert!(s.contains(123));
        assert!(s.contains(12));
        assert!(s.contains(20));
        assert!(s.contains(10));
        assert!(!s.contains(9));
        assert!(!s.contains(21));
        assert!(s.contains(2));
        assert!(s.contains(5));
        assert!(!s.contains(1));
        assert!(!s.contains(6));
        assert_eq!(s.ranges(), &[(2, 5), (10, 20), (123, 123)]);
    }

    #[test]
    fn test_empty() {
        let s = SsiSet::new();
        assert!(s.is_empty());
        assert!(!s.contains(0));
        assert!(!s.contains(MAX_SSI));
    }

    #[test]
    fn test_merge_adjacent_and_overlapping() {
        let mut s = SsiSet::new();
        s.insert_range(10, 20);
        s.insert_range(30, 40);
        s.insert(21);
        assert_eq!(s.ranges(), &[(10, 21), (30, 40)]);
        s.insert_range(22, 29);
        assert_eq!(s.ranges(), &[(10, 40)]);
        s.insert_range(5, 50);
        assert_eq!(s.ranges(), &[(5, 50)]);
        s.insert_range(15, 25);
        assert_eq!(s.ranges(), &[(5, 50)]);
    }

    #[test]
    fn test_insert_spanning_multiple() {
        let mut s = SsiSet::new();
        s.insert_list([1, 5, 9, 13, 100]);
        s.insert_range(4, 14);
        assert_eq!(s.ranges(), &[(1, 1), (4, 14), (100, 100)]);
    }

    #[test]
    fn test_insert_list_unsorted_with_duplicates() {
        let mut s = SsiSet::new();
        s.insert_range(6, 8);
        s.insert_list([5, 3, 4, 3, 50, 9, 49]);
        assert_eq!(s.ranges(), &[(3, 9), (49, 50)]);
    }

    #[test]
    fn test_bounds() {
        let mut s = SsiSet::new();
        s.insert(0);
        s.insert(MAX_SSI);
        assert!(s.contains(0));
        assert!(s.contains(MAX_SSI));
        assert!(!s.contains(1));
        assert!(!s.contains(MAX_SSI + 1));
    }

    #[test]
    fn test_from_ranges() {
        let s = SsiSet::from_ranges([(300, 400), (100, 200), (201, 250), (500, 600), (550, 700)]);
        assert_eq!(s.ranges(), &[(100, 250), (300, 400), (500, 700)]);
        assert!(s.contains(100));
        assert!(s.contains(250));
        assert!(!s.contains(251));
        assert!(s.contains(650));
        assert!(SsiSet::from_ranges([]).is_empty());
    }

    #[test]
    fn test_try_from_ranges() {
        let s = SsiSet::try_from_ranges([(300, 400), (100, 200), (201, 250)]).unwrap();
        assert_eq!(s.ranges(), &[(100, 250), (300, 400)]);
        assert_eq!(
            SsiSet::try_from_ranges([(1, 2), (20, 10)]),
            Err(InvalidSsiRange { start: 20, end: 10 })
        );
        assert_eq!(
            SsiSet::try_from_ranges([(0, MAX_SSI + 1)]),
            Err(InvalidSsiRange {
                start: 0,
                end: MAX_SSI + 1
            })
        );
        assert!(SsiSet::try_from_ranges([]).unwrap().is_empty());
    }

    #[test]
    fn test_all() {
        let s = SsiSet::all();
        assert_eq!(s.ranges(), &[(0, MAX_SSI)]);
        assert!(s.contains(0) && s.contains(MAX_SSI));
    }

    #[test]
    fn test_remove() {
        let mut s = SsiSet::from_ranges([(10, 20), (30, 40)]);
        s.remove(15); // split
        assert_eq!(s.ranges(), &[(10, 14), (16, 20), (30, 40)]);
        s.remove(10); // trim start
        s.remove(40); // trim end
        assert_eq!(s.ranges(), &[(11, 14), (16, 20), (30, 39)]);
        s.remove(25); // absent
        s.remove(MAX_SSI);
        assert_eq!(s.ranges(), &[(11, 14), (16, 20), (30, 39)]);

        let mut s = SsiSet::new();
        s.insert(7);
        s.remove(7); // whole single-SSI range
        assert!(s.is_empty());
    }

    #[test]
    fn test_remove_range() {
        let mut s = SsiSet::from_ranges([(10, 20), (30, 40), (50, 60), (70, 80)]);
        s.remove_range(15, 55); // spans several ranges, leaves remainders on both sides
        assert_eq!(s.ranges(), &[(10, 14), (56, 60), (70, 80)]);
        s.remove_range(21, 55); // gap only
        assert_eq!(s.ranges(), &[(10, 14), (56, 60), (70, 80)]);
        s.remove_range(0, 100); // everything
        assert!(s.is_empty());

        let mut s = SsiSet::all();
        s.remove_range(0, 9);
        s.remove_range(100, MAX_SSI);
        assert_eq!(s.ranges(), &[(10, 99)]);
        s.remove_ranges([(20, 29), (50, 59)]);
        assert_eq!(s.ranges(), &[(10, 19), (30, 49), (60, 99)]);
    }

    #[test]
    fn test_remove_list() {
        let mut s = SsiSet::from_ranges([(1, 10)]);
        s.remove_list([5, 3, 3, 100, 10, 1]);
        assert_eq!(s.ranges(), &[(2, 2), (4, 4), (6, 9)]);
    }

    #[test]
    #[should_panic]
    fn test_remove_inverted_range_rejected() {
        SsiSet::all().remove_range(20, 10);
    }

    #[test]
    #[should_panic]
    fn test_remove_out_of_range_rejected() {
        SsiSet::all().remove(MAX_SSI + 1);
    }

    #[test]
    #[should_panic]
    fn test_from_ranges_inverted_rejected() {
        SsiSet::from_ranges([(200, 100)]);
    }

    #[test]
    #[should_panic]
    fn test_out_of_range_rejected() {
        SsiSet::new().insert(MAX_SSI + 1);
    }

    #[test]
    #[should_panic]
    fn test_inverted_range_rejected() {
        SsiSet::new().insert_range(20, 10);
    }
}
