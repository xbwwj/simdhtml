//! Byte-column masks over the document's tag and attribute tables.
//!
//! Both engines start a query from a name: CSS builds one mask per tag or
//! attribute name and combines masks with bit operations, XPath narrows a
//! descendant step to the elements with one tag code.  A name mask is a scan of
//! a dense column, which is what the SIMD kernels here do.

use simdhtml::document::Document;
use simdhtml::document::id::NodeId;

use crate::bitset::BitSet;

/// Scalar key mask used when AVX2 is unavailable or the key is too long.
fn key_mask_scalar(
    doc: &Document<'_>,
    starts: &[u32],
    lens: &[u16],
    count: usize,
    needle: &[u8],
    resolve: impl Fn(usize) -> NodeId,
    mask: &mut BitSet,
) {
    for i in 0..count {
        let len = lens[i] as usize;
        if len != needle.len() {
            continue;
        }
        let start = starts[i] as usize;
        if !doc.input[start..start + len].eq_ignore_ascii_case(needle) {
            continue;
        }
        let node = resolve(i);
        if node != NodeId::NONE {
            mask.set(node);
        }
    }
}

/// Sets every element whose tag code is `code`: one byte per tag token makes
/// this a dense `cmpeq`+`movemask` scan (measured 0.22 vs 7.90 cycles per tag).
pub(crate) fn tag_code_mask(doc: &Document<'_>, code: u8, mask: &mut BitSet) {
    #[cfg(target_arch = "x86_64")]
    {
        if doc.tags.code.len() >= 64 && simdhtml::simd::avx512_available() {
            // SAFETY: AVX-512 checked above; the kernel bounds-checks its tail.
            unsafe { tag_code_mask_avx512(doc, code, mask) };
            return;
        }
        if doc.tags.code.len() >= 32 && simdhtml::simd::avx2_available() {
            // SAFETY: AVX2 checked above; the kernel bounds-checks its tail.
            unsafe { tag_code_mask_avx2(doc, code, mask) };
            return;
        }
    }
    #[cfg(target_arch = "aarch64")]
    {
        if doc.tags.code.len() >= 16 && simdhtml::simd::neon_available() {
            // SAFETY: NEON is part of the base aarch64 ISA.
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
            if node != NodeId::NONE {
                mask.set(node);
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
                if node != NodeId::NONE {
                    mask.set(node);
                }
                bits &= bits - 1;
            }
            i += 64;
        }
        for (k, item) in codes.iter().enumerate().skip(i) {
            if *item == code {
                let node = doc.tags.element[k];
                if node != NodeId::NONE {
                    mask.set(node);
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
                if node != NodeId::NONE {
                    mask.set(node);
                }
                bits &= bits - 1;
            }
            i += 16;
        }
        for (k, item) in codes.iter().enumerate().skip(i) {
            if *item == code {
                let node = doc.tags.element[k];
                if node != NodeId::NONE {
                    mask.set(node);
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
                if node != NodeId::NONE {
                    mask.set(node);
                }
                bits &= bits - 1;
            }
            i += 32;
        }
        for (k, item) in codes.iter().enumerate().skip(i) {
            if *item == code {
                let node = doc.tags.element[k];
                if node != NodeId::NONE {
                    mask.set(node);
                }
            }
        }
    }
}

/// Folds `A-Z` to `a-z` in 8-bit lanes.
///
/// `| 0x20` alone would also merge `@`/`` ` ``, `[`/`{` and every non-ASCII pair
/// (`0xC3`/`0xE3`), all of which are legal bytes in an HTML name.  Comparing the
/// range against `A-Z` folds ASCII letters only, and leaves `0x80` and above
/// untouched because they are negative as `i8`.
#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn fold_ascii_lower(v: std::arch::x86_64::__m256i) -> std::arch::x86_64::__m256i {
    use std::arch::x86_64::{
        _mm256_and_si256, _mm256_cmpgt_epi8, _mm256_or_si256, _mm256_set1_epi8,
    };

    let upper = _mm256_and_si256(
        _mm256_cmpgt_epi8(v, _mm256_set1_epi8(0x40)),
        _mm256_cmpgt_epi8(_mm256_set1_epi8(0x5B), v),
    );
    _mm256_or_si256(v, _mm256_and_si256(upper, _mm256_set1_epi8(0x20)))
}

/// Key count below which the scalar loop beats a vector scan.
const KEY_MASK_MIN: usize = 64;

/// Builds a node mask for a short, case-insensitive key (tag or attribute name).
/// `starts`/`lens` are the key spans; `resolve` maps a key index to its element
/// (`NodeId::NONE` for keys that own none, such as end tags).
pub(crate) fn key_mask(
    doc: &Document<'_>,
    starts: &[u32],
    lens: &[u16],
    count: usize,
    name: &str,
    resolve: impl Fn(usize) -> NodeId + Copy,
    mask: &mut BitSet,
) {
    let needle = name.as_bytes();
    if count >= KEY_MASK_MIN && !needle.is_empty() && needle.len() <= 8 {
        #[cfg(target_arch = "x86_64")]
        {
            if std::is_x86_feature_detected!("avx2") {
                // SAFETY: AVX2 checked above; the kernel bounds-checks its tail.
                unsafe { key_mask_avx2(doc, starts, lens, count, needle, resolve, mask) };
                return;
            }
        }
    }
    key_mask_scalar(doc, starts, lens, count, needle, resolve, mask);
}

#[cfg(target_arch = "x86_64")]
#[target_feature(enable = "avx2")]
unsafe fn key_mask_avx2(
    doc: &Document<'_>,
    starts: &[u32],
    lens: &[u16],
    count: usize,
    needle: &[u8],
    resolve: impl Fn(usize) -> NodeId + Copy,
    mask: &mut BitSet,
) {
    unsafe {
        if needle.len() <= 4 {
            key_mask_avx2_4(doc, starts, lens, count, needle, resolve, mask);
        } else {
            key_mask_avx2_8(doc, starts, lens, count, needle, resolve, mask);
        }
    }

    #[target_feature(enable = "avx2")]
    unsafe fn key_mask_avx2_4(
        doc: &Document<'_>,
        starts: &[u32],
        lens: &[u16],
        count: usize,
        needle: &[u8],
        resolve: impl Fn(usize) -> NodeId + Copy,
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
                let masked = _mm256_and_si256(fold_ascii_lower(gathered), byte_mask);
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
                    if node != NodeId::NONE {
                        mask.set(node);
                    }
                    bits &= bits - 1;
                }
                i += 8;
            }
            key_mask_scalar(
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

    #[target_feature(enable = "avx2")]
    unsafe fn key_mask_avx2_8(
        doc: &Document<'_>,
        starts: &[u32],
        lens: &[u16],
        count: usize,
        needle: &[u8],
        resolve: impl Fn(usize) -> NodeId + Copy,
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
                let masked = _mm256_and_si256(fold_ascii_lower(gathered), byte_mask);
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
                    if node != NodeId::NONE {
                        mask.set(node);
                    }
                    bits &= bits - 1;
                }
                i += 4;
            }
            key_mask_scalar(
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

    /// `KEY_MASK_MIN` elements carrying attribute `name`, preceded by one element
    /// per `extra` name: keys past the first `KEY_MASK_MIN` fall into a kernel's
    /// scalar tail, so the interesting names go first.
    fn key_doc(name: &str, extra: &[&str]) -> (Vec<u8>, usize) {
        let mut html = String::new();
        for extra in extra {
            html.push_str("<i ");
            html.push_str(extra);
            html.push_str("=1>");
        }
        for _ in 0..KEY_MASK_MIN {
            html.push_str("<i ");
            html.push_str(name);
            html.push_str("=1>");
        }
        (html.into_bytes(), KEY_MASK_MIN + extra.len())
    }

    fn attr_key_mask(doc: &Document<'_>, name: &str) -> Vec<NodeId> {
        let mut mask = BitSet::new(doc.nodes.len());
        key_mask(
            doc,
            &doc.attrs.name_start,
            &doc.attrs.name_len,
            doc.attrs.len(),
            name,
            |attr| {
                let tag = doc.attrs.tag[attr].index();
                doc.tags.element[tag]
            },
            &mut mask,
        );
        mask.iter_set().collect()
    }

    #[test]
    fn key_mask_ignores_ascii_case() {
        let (html, keys) = key_doc("ab", &["AB"]);
        let doc = Document::parse(&html).expect("parse");
        assert_eq!(doc.attrs.len(), keys);
        assert_eq!(attr_key_mask(&doc, "ab").len(), keys);
    }

    #[test]
    fn key_mask_folds_letters_only() {
        // `[` and `{` differ only in bit 5: folding every byte would make the
        // selector name `{` match the attribute name `[`.
        let (html, _) = key_doc("ab", &["["]);
        let doc = Document::parse(&html).expect("parse");
        assert_eq!(attr_key_mask(&doc, "{"), Vec::<NodeId>::new());
        assert_eq!(attr_key_mask(&doc, "["), vec![doc.tags.element[0]]);
    }
}
