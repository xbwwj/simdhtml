//! SIMD-accelerated candidate masks for tag and attribute lookup.
//!
//! Tag and attribute names are resolved by scanning their byte ranges, while
//! tag codes are matched directly against the tag-code column. The resulting
//! node masks are used by CSS and XPath evaluation to narrow candidate sets.

use simdhtml::document::node::NodeKind;
use simdhtml::document::tape::KIND_MASK;
use simdhtml::document::{Document, NONE};

use crate::bitset::BitSet;

/// Builds a node mask by comparing tag or attribute names using scalar
/// ASCII case-insensitive matching.
fn name_mask_scalar(
    doc: &Document<'_>,
    starts: &[u32],
    lens: &[u16],
    count: usize,
    needle: &[u8],
    resolve: impl Fn(usize) -> u32,
    mask: &mut BitSet,
) {
    for i in 0..count {
        let len = lens[i] as usize;
        if len != needle.len() {
            continue;
        }
        let start = starts[i] as usize;
        if !doc.input.as_bytes()[start..start + len].eq_ignore_ascii_case(needle) {
            continue;
        }
        let node = resolve(i);
        if node != NONE {
            mask.insert(node as usize);
        }
    }
}

/// Adds nodes whose tag code matches `code` to `mask`.
///
/// Scans the dense tag-code column using the best available SIMD
/// implementation, falling back to scalar matching when necessary.
pub(crate) fn tag_code_mask(doc: &Document<'_>, code: u8, mask: &mut BitSet) {
    #[cfg(target_arch = "x86_64")]
    {
        let features = simdhtml::simd::simd_features();
        if doc.tags.code.len() >= 64 && features.avx512 {
            unsafe { tag_code_mask_avx512(doc, code, mask) };
            return;
        }
        if doc.tags.code.len() >= 32 && features.avx2 {
            unsafe { tag_code_mask_avx2(doc, code, mask) };
            return;
        }
    }

    #[cfg(target_arch = "aarch64")]
    {
        if doc.tags.code.len() >= 16 {
            unsafe { tag_code_mask_neon(doc, code, mask) };
            return;
        }
    }

    tag_code_mask_scalar(doc, code, mask);
}

fn tag_code_mask_scalar(doc: &Document<'_>, code: u8, mask: &mut BitSet) {
    for (i, &c) in doc.tags.code.iter().enumerate() {
        if c == code {
            let node = doc.tags.element[i];
            if node != NONE {
                mask.insert(node as usize);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512bw")]
unsafe fn tag_code_mask_avx512(doc: &Document<'_>, code: u8, mask: &mut BitSet) {
    use std::arch::x86_64::{
        __m512i, _mm512_cmpeq_epi8_mask, _mm512_loadu_si512, _mm512_set1_epi8,
    };
    unsafe {
        let codes = &doc.tags.code;
        let needle = _mm512_set1_epi8(code as i8);
        let mut i = 0usize;
        while i + 64 <= codes.len() {
            let v = _mm512_loadu_si512(codes.as_ptr().add(i).cast::<__m512i>());
            let mut bits = _mm512_cmpeq_epi8_mask(v, needle);
            while bits != 0 {
                let j = bits.trailing_zeros() as usize;
                let node = doc.tags.element[i + j];
                if node != NONE {
                    mask.insert(node as usize);
                }
                bits &= bits - 1;
            }
            i += 64;
        }
        for (k, item) in codes.iter().enumerate().skip(i) {
            if *item == code {
                let node = doc.tags.element[k];
                if node != NONE {
                    mask.insert(node as usize);
                }
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn tag_code_mask_neon(doc: &Document<'_>, code: u8, mask: &mut BitSet) {
    use std::arch::aarch64::{vceqq_u8, vdupq_n_u8, vld1q_u8};

    use simdhtml::simd::neon::movemask_u16;

    unsafe {
        let codes = &doc.tags.code;
        let needle = vdupq_n_u8(code);
        let mut i = 0usize;
        while i + 16 <= codes.len() {
            let v = vld1q_u8(codes.as_ptr().add(i));
            let mut bits = movemask_u16(vceqq_u8(v, needle));
            while bits != 0 {
                let j = bits.trailing_zeros() as usize;
                let node = doc.tags.element[i + j];
                if node != NONE {
                    mask.insert(node as usize);
                }
                bits &= bits - 1;
            }
            i += 16;
        }
        for (k, item) in codes.iter().enumerate().skip(i) {
            if *item == code {
                let node = doc.tags.element[k];
                if node != NONE {
                    mask.insert(node as usize);
                }
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn tag_code_mask_avx2(doc: &Document<'_>, code: u8, mask: &mut BitSet) {
    use std::arch::x86_64::{
        __m256i, _mm256_cmpeq_epi8, _mm256_loadu_si256, _mm256_movemask_epi8, _mm256_set1_epi8,
    };
    unsafe {
        let codes = &doc.tags.code;
        let needle = _mm256_set1_epi8(code as i8);
        let mut i = 0usize;
        while i + 32 <= codes.len() {
            let v = _mm256_loadu_si256(codes.as_ptr().add(i).cast::<__m256i>());
            let mut bits = _mm256_movemask_epi8(_mm256_cmpeq_epi8(v, needle)) as u32;
            while bits != 0 {
                let j = bits.trailing_zeros() as usize;
                let node = doc.tags.element[i + j];
                if node != NONE {
                    mask.insert(node as usize);
                }
                bits &= bits - 1;
            }
            i += 32;
        }
        for (k, item) in codes.iter().enumerate().skip(i) {
            if *item == code {
                let node = doc.tags.element[k];
                if node != NONE {
                    mask.insert(node as usize);
                }
            }
        }
    }
}

/// Adds nodes whose kind column, masked with [`KIND_MASK`], matches `kind`.
///
/// Unlike [`tag_code_mask`] the column is indexed by node id, so this needs no
/// reverse mapping.
pub(crate) fn kind_mask(doc: &Document<'_>, kind: NodeKind, mask: &mut BitSet) {
    let needle = kind.bits();
    #[cfg(target_arch = "x86_64")]
    {
        let features = simdhtml::simd::simd_features();
        if doc.nodes.kind.len() >= 64 && features.avx512 {
            unsafe { kind_mask_avx512(doc, needle, mask) };
            return;
        }
        if doc.nodes.kind.len() >= 32 && features.avx2 {
            unsafe { kind_mask_avx2(doc, needle, mask) };
            return;
        }
    }

    #[cfg(target_arch = "aarch64")]
    {
        if doc.nodes.kind.len() >= 16 {
            unsafe { kind_mask_neon(doc, needle, mask) };
            return;
        }
    }

    kind_mask_scalar(doc, needle, mask);
}

fn kind_mask_scalar(doc: &Document<'_>, needle: u8, mask: &mut BitSet) {
    for (id, &byte) in doc.nodes.kind.iter().enumerate() {
        if byte & KIND_MASK == needle {
            mask.insert(id);
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx512f,avx512bw")]
unsafe fn kind_mask_avx512(doc: &Document<'_>, needle: u8, mask: &mut BitSet) {
    use std::arch::x86_64::{
        __m512i, _mm512_and_si512, _mm512_cmpeq_epi8_mask, _mm512_loadu_si512, _mm512_set1_epi8,
    };
    unsafe {
        let kinds = &doc.nodes.kind;
        let kind_bits = _mm512_set1_epi8(KIND_MASK as i8);
        let needle_v = _mm512_set1_epi8(needle as i8);
        let mut i = 0usize;
        while i + 64 <= kinds.len() {
            let v = _mm512_loadu_si512(kinds.as_ptr().add(i).cast::<__m512i>());
            let mut bits = _mm512_cmpeq_epi8_mask(_mm512_and_si512(v, kind_bits), needle_v);
            while bits != 0 {
                let j = bits.trailing_zeros() as usize;
                mask.insert(i + j);
                bits &= bits - 1;
            }
            i += 64;
        }
        for (offset, &byte) in kinds[i..].iter().enumerate() {
            if byte & KIND_MASK == needle {
                mask.insert(i + offset);
            }
        }
    }
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn kind_mask_avx2(doc: &Document<'_>, needle: u8, mask: &mut BitSet) {
    use std::arch::x86_64::{
        __m256i, _mm256_and_si256, _mm256_cmpeq_epi8, _mm256_loadu_si256, _mm256_movemask_epi8,
        _mm256_set1_epi8,
    };
    unsafe {
        let kinds = &doc.nodes.kind;
        let kind_bits = _mm256_set1_epi8(KIND_MASK as i8);
        let needle_v = _mm256_set1_epi8(needle as i8);
        let mut i = 0usize;
        while i + 32 <= kinds.len() {
            let v = _mm256_loadu_si256(kinds.as_ptr().add(i).cast::<__m256i>());
            let mut bits =
                _mm256_movemask_epi8(_mm256_cmpeq_epi8(_mm256_and_si256(v, kind_bits), needle_v))
                    as u32;
            while bits != 0 {
                let j = bits.trailing_zeros() as usize;
                mask.insert(i + j);
                bits &= bits - 1;
            }
            i += 32;
        }
        for (offset, &byte) in kinds[i..].iter().enumerate() {
            if byte & KIND_MASK == needle {
                mask.insert(i + offset);
            }
        }
    }
}

#[cfg(target_arch = "aarch64")]
#[target_feature(enable = "neon")]
unsafe fn kind_mask_neon(doc: &Document<'_>, needle: u8, mask: &mut BitSet) {
    use std::arch::aarch64::{vandq_u8, vceqq_u8, vdupq_n_u8, vld1q_u8};

    use simdhtml::simd::neon::movemask_u16;

    unsafe {
        let kinds = &doc.nodes.kind;
        let kind_bits = vdupq_n_u8(KIND_MASK);
        let needle_v = vdupq_n_u8(needle);
        let mut i = 0usize;
        while i + 16 <= kinds.len() {
            let v = vld1q_u8(kinds.as_ptr().add(i));
            let mut bits = movemask_u16(vceqq_u8(vandq_u8(v, kind_bits), needle_v));
            while bits != 0 {
                let j = bits.trailing_zeros() as usize;
                mask.insert(i + j);
                bits &= bits - 1;
            }
            i += 16;
        }
        for (offset, &byte) in kinds[i..].iter().enumerate() {
            if byte & KIND_MASK == needle {
                mask.insert(i + offset);
            }
        }
    }
}

/// Converts ASCII `A-Z` to `a-z` in each byte lane.
///
/// Other bytes are preserved. In particular, this avoids the incorrect
/// equivalences introduced by blindly OR-ing every byte with `0x20`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn ascii_lowercase_256(v: std::arch::x86_64::__m256i) -> std::arch::x86_64::__m256i {
    use std::arch::x86_64::{
        _mm256_and_si256, _mm256_cmpgt_epi8, _mm256_or_si256, _mm256_set1_epi8,
    };

    let upper = _mm256_and_si256(
        _mm256_cmpgt_epi8(v, _mm256_set1_epi8(0x40)),
        _mm256_cmpgt_epi8(_mm256_set1_epi8(0x5B), v),
    );
    _mm256_or_si256(v, _mm256_and_si256(upper, _mm256_set1_epi8(0x20)))
}

/// Minimum number of names required to use the SIMD name-matching path.
const NAME_MASK_SIMD_THRESHOLD: usize = 64;

/// Builds a node mask for elements with the given tag or attribute name.
///
/// Compares names using ASCII case-insensitive matching. The source table
/// is described by byte offsets and lengths, while `resolve` maps each
/// matching entry to its owning element.
pub(crate) fn name_mask(
    doc: &Document<'_>,
    starts: &[u32],
    lens: &[u16],
    count: usize,
    name: &str,
    resolve: impl Fn(usize) -> u32 + Copy,
    mask: &mut BitSet,
) {
    let needle = name.as_bytes();
    if count >= NAME_MASK_SIMD_THRESHOLD && !needle.is_empty() && needle.len() <= 8 {
        #[cfg(target_arch = "x86_64")]
        {
            if simdhtml::simd::simd_features().avx2 {
                // SAFETY: AVX2 checked above; the kernel bounds-checks its tail.
                unsafe { name_mask_avx2(doc, starts, lens, count, needle, resolve, mask) };
                return;
            }
        }
    }
    name_mask_scalar(doc, starts, lens, count, needle, resolve, mask);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn name_mask_avx2(
    doc: &Document<'_>,
    starts: &[u32],
    lens: &[u16],
    count: usize,
    needle: &[u8],
    resolve: impl Fn(usize) -> u32 + Copy,
    mask: &mut BitSet,
) {
    unsafe {
        if needle.len() <= 4 {
            key_mask_avx2_u32(doc, starts, lens, count, needle, resolve, mask);
        } else {
            key_mask_avx2_u64(doc, starts, lens, count, needle, resolve, mask);
        }
    }

    /// Matches names using 32-bit gathered input words.
    #[target_feature(enable = "avx2")]
    unsafe fn key_mask_avx2_u32(
        doc: &Document<'_>,
        starts: &[u32],
        lens: &[u16],
        count: usize,
        needle: &[u8],
        resolve: impl Fn(usize) -> u32 + Copy,
        mask: &mut BitSet,
    ) {
        unsafe {
            use std::arch::x86_64::{
                __m128i, __m256, __m256i, _mm_loadu_si128, _mm256_and_si256, _mm256_cmpeq_epi32,
                _mm256_cvtepu16_epi32, _mm256_i32gather_epi32, _mm256_loadu_si256,
                _mm256_movemask_ps, _mm256_set1_epi32,
            };

            let len = needle.len();
            let mut expected = 0u32;
            for (i, &b) in needle.iter().enumerate() {
                expected |= u32::from(b.to_ascii_lowercase()) << (i * 8);
            }
            let byte_mask: u32 = if len == 4 {
                u32::MAX
            } else {
                (1u32 << (len * 8)) - 1
            };
            let expected = _mm256_set1_epi32(expected as i32);
            let byte_mask = _mm256_set1_epi32(byte_mask as i32);
            let needle_len = _mm256_set1_epi32(len as i32);
            let input = doc.input.as_ptr();
            let starts_ptr = starts.as_ptr();
            let lens_ptr = lens.as_ptr();
            let mut i = 0usize;

            while i + 8 <= count {
                let mut max_start = 0usize;
                for j in 0..8 {
                    max_start = max_start.max(starts[i + j] as usize);
                }
                if max_start + 4 > doc.input.len() {
                    break;
                }
                let idx = _mm256_loadu_si256(starts_ptr.add(i).cast::<__m256i>());
                let gathered = _mm256_i32gather_epi32(input.cast::<i32>(), idx, 1);
                let masked = _mm256_and_si256(ascii_lowercase_256(gathered), byte_mask);
                let bytes_ok = _mm256_cmpeq_epi32(masked, expected);
                let lenv =
                    _mm256_cvtepu16_epi32(_mm_loadu_si128(lens_ptr.add(i).cast::<__m128i>()));
                let len_ok = _mm256_cmpeq_epi32(lenv, needle_len);
                let mut bits =
                    (_mm256_movemask_ps(std::mem::transmute::<__m256i, __m256>(bytes_ok))
                        & _mm256_movemask_ps(std::mem::transmute::<__m256i, __m256>(len_ok)))
                        as u32;
                while bits != 0 {
                    let j = bits.trailing_zeros() as usize;
                    let node = resolve(i + j);
                    if node != NONE {
                        mask.insert(node as usize);
                    }
                    bits &= bits - 1;
                }
                i += 8;
            }
            name_mask_scalar(
                doc,
                &starts[i..],
                &lens[i..],
                count - i,
                needle,
                |j| resolve(i + j),
                mask,
            );
        }
    }

    /// Matches names using 64-bit gathered input words.
    #[target_feature(enable = "avx2")]
    unsafe fn key_mask_avx2_u64(
        doc: &Document<'_>,
        starts: &[u32],
        lens: &[u16],
        count: usize,
        needle: &[u8],
        resolve: impl Fn(usize) -> u32 + Copy,
        mask: &mut BitSet,
    ) {
        unsafe {
            use std::arch::x86_64::{
                __m128i, __m256, __m256d, __m256i, _mm_loadu_si128, _mm256_and_si256,
                _mm256_cmpeq_epi32, _mm256_cmpeq_epi64, _mm256_cvtepu16_epi32,
                _mm256_i32gather_epi64, _mm256_movemask_pd, _mm256_movemask_ps, _mm256_set1_epi32,
                _mm256_set1_epi64x,
            };

            let len = needle.len();
            let mut expected = 0u64;
            for (i, &b) in needle.iter().enumerate() {
                expected |= u64::from(b.to_ascii_lowercase()) << (i * 8);
            }
            let byte_mask: u64 = if len == 8 {
                u64::MAX
            } else {
                (1u64 << (len * 8)) - 1
            };
            let expected = _mm256_set1_epi64x(expected as i64);
            let byte_mask = _mm256_set1_epi64x(byte_mask as i64);
            let needle_len = _mm256_set1_epi32(len as i32);
            let input = doc.input.as_ptr();
            let starts_ptr = starts.as_ptr();
            let lens_ptr = lens.as_ptr();
            let mut i = 0usize;

            while i + 4 <= count {
                let mut max_start = 0usize;
                for j in 0..4 {
                    max_start = max_start.max(starts[i + j] as usize);
                }
                if max_start + 8 > doc.input.len() {
                    break;
                }
                let idx = _mm_loadu_si128(starts_ptr.add(i).cast::<__m128i>());
                let gathered = _mm256_i32gather_epi64(input.cast::<i64>(), idx, 1);
                let masked = _mm256_and_si256(ascii_lowercase_256(gathered), byte_mask);
                let bytes_ok = _mm256_cmpeq_epi64(masked, expected);
                let lenv =
                    _mm256_cvtepu16_epi32(_mm_loadu_si128(lens_ptr.add(i).cast::<__m128i>()));
                let len_ok = _mm256_cmpeq_epi32(lenv, needle_len);
                let mut bits =
                    (_mm256_movemask_pd(std::mem::transmute::<__m256i, __m256d>(bytes_ok))
                        & (_mm256_movemask_ps(std::mem::transmute::<__m256i, __m256>(len_ok))
                            & 0xF)) as u32;
                while bits != 0 {
                    let j = bits.trailing_zeros() as usize;
                    let node = resolve(i + j);
                    if node != NONE {
                        mask.insert(node as usize);
                    }
                    bits &= bits - 1;
                }
                i += 4;
            }
            name_mask_scalar(
                doc,
                &starts[i..],
                &lens[i..],
                count - i,
                needle,
                |j| resolve(i + j),
                mask,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn make_name_mask_input(name: &str, extra: &[&str]) -> Vec<u8> {
        let mut html = String::new();
        for extra in extra {
            html.push_str("<i ");
            html.push_str(extra);
            html.push_str("=1>");
        }
        for _ in 0..NAME_MASK_SIMD_THRESHOLD {
            html.push_str("<i ");
            html.push_str(name);
            html.push_str("=1>");
        }
        html.into_bytes()
    }

    fn attribute_name_mask(doc: &Document<'_>, name: &str) -> Vec<u32> {
        let mut mask = BitSet::new_empty(doc.nodes.len());
        name_mask(
            doc,
            &doc.attrs.name_start,
            &doc.attrs.name_len,
            doc.attrs.len(),
            name,
            |attr| {
                let tag = doc.attrs.tag[attr] as usize;
                doc.tags.element[tag]
            },
            &mut mask,
        );
        mask.iter().map(|i| i as u32).collect()
    }

    #[test]
    fn attribute_names_match_ascii_case_insensitively() {
        let html = b"<i ab=1><i AB=1><i Ab=1><i ac=1>";
        let doc = Document::parse(html).unwrap();

        let matches = attribute_name_mask(&doc, "ab");

        assert_eq!(
            matches,
            vec![
                doc.tags.element[0],
                doc.tags.element[1],
                doc.tags.element[2]
            ]
        );
    }

    #[test]
    fn attribute_names_do_not_fold_non_ascii_bytes() {
        let html = make_name_mask_input("ab", &["["]);
        let doc = Document::parse(&html).expect("parse");

        assert_eq!(attribute_name_mask(&doc, "{"), Vec::<u32>::new());
        assert_eq!(attribute_name_mask(&doc, "["), vec![doc.tags.element[0]]);
    }
}
