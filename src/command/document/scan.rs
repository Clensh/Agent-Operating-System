use std::borrow::Cow;

// Strings without escapes borrow the original bytes. The indexer checks
// UTF-8 before parsing. On output, matching a borrowed slice against the
// validated reference also proves UTF-8 validity. Raw controls are forbidden.
pub(super) struct Cursor<'a> {
    pub doc: &'a [u8],
    pub pos: usize,
}

impl<'a> Cursor<'a> {
    // Both the reference and the input supply eight readable bytes.
    // Compare just the requested prefix, independent of byte alignment.
    #[inline]
    pub fn prefix(&self, expected: u64, len: usize) -> bool {
        self.doc[self.pos..].first_chunk::<8>().is_some_and(|s| {
            (u64::from_le_bytes(*s) ^ expected).trailing_zeros() as usize >= len * 8
        })
    }

    #[inline]
    pub fn skip(&mut self) {
        while matches!(self.doc.get(self.pos), Some(b' ' | b'\r' | b'\n' | b'\t')) {
            self.pos += 1;
        }
    }
    // Most indentation fits in one word. Consume only verified space
    // bytes, then allow arbitrary legal whitespace after that prefix.
    #[inline]
    pub fn leading<const INDENT: bool>(&mut self) {
        if INDENT
            && let Some(s) = self.doc[self.pos..].first_chunk::<16>()
            && s[0] == b'\n'
        {
            let mismatch = u128::from_le_bytes(*s) ^ u128::from_le_bytes(*b"\n               ");
            self.pos += mismatch.trailing_zeros() as usize / 8;
        }
        self.skip();
    }

    #[inline]
    pub fn at(&mut self, byte: u8) -> bool {
        self.skip();
        if self.doc.get(self.pos) == Some(&byte) {
            self.pos += 1;
            true
        } else {
            false
        }
    }

    #[inline(always)]
    pub fn string<const CHECK: bool>(&mut self) -> Option<Cow<'a, [u8]>> {
        let start = self.pos;
        let token = self.doc.get(start..)?;
        let bytes = token.strip_prefix(b"\"")?;
        // Bound both the search and decoding. Escapes count by their
        // encoded length, including every backslash and hex digit.
        let data = &bytes[..bytes.len().min((1 << 20) + 1)];
        let at = marker::<CHECK>(data)?;
        match data[at] {
            b'"' => {
                self.pos += at + 2;
                Some(Cow::Borrowed(&data[..at]))
            }
            b'\\' => self.escaped(&token[..data.len() + 1]),
            _ => None,
        }
    }

    fn escaped(&mut self, token: &[u8]) -> Option<Cow<'a, [u8]>> {
        // A JSON string is self-delimiting. Let one decoder find its end
        // and validate all escapes, including paired UTF-16 surrogates.
        let mut stream = serde_json::Deserializer::from_slice(token).into_iter::<String>();
        let text = stream.next()?.ok()?;
        self.pos += stream.byte_offset();
        Some(Cow::Owned(text.into_bytes()))
    }
}

// Locate the first quote, backslash or forbidden control in one pass.
// A validated reference can skip the control check. A borrowed output
// still has to match the reference, which proves valid UTF-8.
#[inline(always)]
fn marker<const CHECK: bool>(bytes: &[u8]) -> Option<usize> {
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    let mut at = 0;
    #[cfg(not(all(target_arch = "x86_64", target_feature = "sse2")))]
    let at = 0;
    #[cfg(all(target_arch = "x86_64", target_feature = "sse2"))]
    while let Some(block) = bytes[at..].first_chunk::<16>() {
        use std::arch::x86_64::*;
        // SAFETY: The target supports SSE2. first_chunk proves 16 readable
        // bytes and loadu has no alignment requirement.
        let mask = unsafe {
            let v = _mm_loadu_si128(block.as_ptr().cast());
            let quotes = _mm_cmpeq_epi8(v, _mm_set1_epi8(b'"' as i8));
            let slashes = _mm_cmpeq_epi8(v, _mm_set1_epi8(b'\\' as i8));
            let mut end = _mm_or_si128(quotes, slashes);
            if CHECK {
                let edge = _mm_set1_epi8(31);
                let controls = _mm_cmpeq_epi8(_mm_max_epu8(v, edge), edge);
                end = _mm_or_si128(end, controls);
            }
            _mm_movemask_epi8(end) as u32
        };
        if mask != 0 {
            return Some(at + mask.trailing_zeros() as usize);
        }
        at += 16;
    }
    let tail = &bytes[at..];
    let last = memchr::memchr2(b'"', b'\\', tail)?;
    if CHECK && tail[..last].iter().any(|&b| b < 32) {
        return None;
    }
    Some(at + last)
}
// Called only for a value in the reference. The enclosing array,
// object or root must still verify the delimiter after this token.
impl Cursor<'_> {
    pub(super) fn scalar(&mut self) -> bool {
        let bytes = &self.doc[self.pos..];
        let width = match bytes.first() {
            Some(b'n') if bytes.starts_with(b"null") => 4,
            Some(b't') if bytes.starts_with(b"true") => 4,
            Some(b'f') if bytes.starts_with(b"false") => 5,
            Some(b'-' | b'0'..=b'9') => {
                let Some(end) = number(bytes) else {
                    return false;
                };
                end
            }
            _ => return false,
        };
        self.pos += width;
        true
    }
}

// Read the JSON grammar directly. Never allocate a number or round it
// through a machine type. Requiring a digit also rules out empty exponents.
#[inline]
fn digits(bytes: &[u8], mut at: usize) -> Option<usize> {
    let first = at;
    while matches!(bytes.get(at), Some(b'0'..=b'9')) {
        at += 1;
    }
    (at != first).then_some(at)
}

#[inline]
fn number(bytes: &[u8]) -> Option<usize> {
    let mut at = usize::from(bytes[0] == b'-');
    if bytes.get(at) == Some(&b'0') {
        at += 1;
    } else {
        at = digits(bytes, at)?;
    }
    if bytes.get(at) == Some(&b'.') {
        at = digits(bytes, at + 1)?;
    }
    if matches!(bytes.get(at), Some(b'e' | b'E')) {
        at += 1;
        if matches!(bytes.get(at), Some(b'-' | b'+')) {
            at += 1;
        }
        at = digits(bytes, at)?;
    }
    Some(at)
}
