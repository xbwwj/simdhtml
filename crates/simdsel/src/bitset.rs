/// A fixed-size bitset.
///
/// Currently we use a fully dense representation. We may switch to mixed/sparse representation
/// if they prove to be more efficient for our case (e.g. cache line), or switch to `roaring`.
///
/// The method names and semantics follow `rustc_index::bit_set::DenseBitSet`.
///
/// Operations involving an element panic if the element is outside the domain; operations
/// involving two bitsets panic if their domain sizes differ.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct BitSet {
    domain_size: usize,
    words: Box<[u64]>,
}

impl BitSet {
    /// Gets the domain size.
    pub const fn domain_size(&self) -> usize {
        self.domain_size
    }

    /// Creates a new, empty bitset with a given `domain_size`.
    pub fn new_empty(domain_size: usize) -> Self {
        Self {
            words: vec![0; domain_size.div_ceil(64)].into_boxed_slice(),
            domain_size,
        }
    }

    /// Clear all elements.
    pub fn clear(&mut self) {
        self.words.fill(0);
    }

    /// Count the number of set bits in the set.
    pub fn count(&self) -> usize {
        self.words.iter().map(|w| w.count_ones() as usize).sum()
    }

    /// Is this set empty?
    pub fn is_empty(&self) -> bool {
        self.words.iter().all(|&w| w == 0)
    }

    /// Returns `true` if this bitset contains `value`.
    ///
    /// # Panics
    ///
    /// If `value` is outside this bitset's domain.
    #[inline]
    pub fn contains(&self, value: usize) -> bool {
        assert!(value < self.domain_size);
        (self.words[value / 64] >> (value % 64)) & 1 != 0
    }

    /// Insert `value`. Returns whether the set has changed.
    #[inline]
    pub fn insert(&mut self, value: usize) -> bool {
        assert!(value < self.domain_size);
        let word = &mut self.words[value / 64];
        let old = *word;
        *word = old | (1u64 << (value % 64));
        *word != old
    }

    /// Remove `value`. Returns whether the set has changed.
    #[inline]
    pub fn remove(&mut self, value: usize) -> bool {
        assert!(value < self.domain_size);
        let word = &mut self.words[value / 64];
        let old = *word;
        *word = old & !(1u64 << (value % 64));
        *word != old
    }

    /// Sets every bit in `range`.
    ///
    /// # Panics
    ///
    /// If `range.end` is outside this bitset's domain.
    pub fn insert_range(&mut self, range: std::ops::Range<usize>) {
        let (start, end) = (range.start, range.end);
        if start >= end {
            return;
        }
        assert!(end <= self.domain_size);
        let (start_word, start_bit) = (start / 64, start % 64);
        let (end_word, end_bit) = (end / 64, end % 64);
        if start_word == end_word {
            self.words[start_word] |= (!0u64 << start_bit) & (!0u64 >> (63 - (end_bit - 1)));
            return;
        }
        self.words[start_word] |= !0u64 << start_bit;
        for word in &mut self.words[start_word + 1..end_word] {
            *word = !0u64;
        }
        if end_bit != 0 {
            self.words[end_word] |= !0u64 >> (64 - end_bit);
        }
    }

    /// Sets `self = self | other`. Returns whether `self` was modified.
    pub fn union(&mut self, other: &Self) -> bool {
        assert_eq!(self.domain_size, other.domain_size);
        update_words(&mut self.words, &other.words, |a, b| a | b)
    }

    /// Sets `self = self & other`. Returns whether `self` was modified.
    pub fn intersect(&mut self, other: &Self) -> bool {
        assert_eq!(self.domain_size, other.domain_size);
        update_words(&mut self.words, &other.words, |a, b| a & b)
    }

    /// Sets `self = self & !other`. Returns whether `self` was modified.
    pub fn subtract(&mut self, other: &Self) -> bool {
        assert_eq!(self.domain_size, other.domain_size);
        update_words(&mut self.words, &other.words, |a, b| a & !b)
    }

    /// Iterates over the indices of set bits in ascending order.
    #[inline]
    pub fn iter(&self) -> impl Iterator<Item = usize> + '_ {
        BitIter {
            word: 0,
            offset: usize::MAX - 63,
            iter: self.words.iter(),
        }
    }
}

/// Applies `f` word-wise and reports whether `lhs` changed.
fn update_words(lhs: &mut [u64], rhs: &[u64], f: impl Fn(u64, u64) -> u64) -> bool {
    let mut changed = false;
    for (a, b) in lhs.iter_mut().zip(rhs) {
        let new = f(*a, *b);
        changed |= new != *a;
        *a = new;
    }
    changed
}

struct BitIter<'a> {
    word: u64,
    offset: usize,
    iter: std::slice::Iter<'a, u64>,
}

impl Iterator for BitIter<'_> {
    type Item = usize;

    #[inline]
    fn next(&mut self) -> Option<Self::Item> {
        loop {
            if self.word != 0 {
                let bit = self.word.trailing_zeros() as usize;
                self.word ^= 1 << bit;
                return Some(bit + self.offset);
            }
            // The initial `offset` is degenerate so that this wraps to 0.
            self.word = *self.iter.next()?;
            self.offset = self.offset.wrapping_add(64);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_get_iter() {
        let mut b = BitSet::new_empty(130);

        assert!(b.insert(0));
        assert!(!b.insert(0));
        b.insert(63);
        b.insert(64);
        b.insert(129);

        assert_eq!(b.iter().collect::<Vec<_>>(), vec![0, 63, 64, 129]);
        assert_eq!(b.count(), 4);
        assert!(b.contains(64));
        assert!(!b.contains(65));
    }

    #[test]
    fn iter_set_skips_empty_words() {
        let mut b = BitSet::new_empty(200);

        assert_eq!(b.iter().next(), None);

        b.insert(0);
        b.insert(191);

        assert_eq!(b.iter().collect::<Vec<_>>(), vec![0, 191]);
    }

    #[test]
    fn boolean_ops() {
        let mut a = BitSet::new_empty(70);
        let mut b = BitSet::new_empty(70);

        a.insert(1);
        a.insert(65);
        b.insert(65);
        assert!(a.intersect(&b));
        assert_eq!(a.iter().collect::<Vec<_>>(), vec![65]);
        assert!(!a.intersect(&b));

        assert!(!a.union(&b));
        assert_eq!(a.count(), 1);

        a.insert(1);
        assert!(a.subtract(&b));
        assert_eq!(a.iter().collect::<Vec<_>>(), vec![1]);

        a.clear();
        assert!(a.is_empty());
    }

    #[test]
    fn insert_range_covers_partial_words() {
        let mut b = BitSet::new_empty(200);
        b.insert_range(3..5);
        b.insert_range(60..70);
        b.insert_range(120..200);
        assert_eq!(
            b.iter().collect::<Vec<_>>(),
            (3..5).chain(60..70).chain(120..200).collect::<Vec<_>>()
        );

        let mut c = BitSet::new_empty(200);
        c.insert_range(5..5);
        assert!(c.is_empty());

        let mut d = BitSet::new_empty(128);
        d.insert_range(0..128);
        assert_eq!(d.count(), 128);
    }
}
