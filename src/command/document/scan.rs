use std::borrow::Cow;

// Strings without escapes borrow the original bytes. Reference syntax has
// already been checked. On output, matching a borrowed slice against the
// validated reference also proves UTF-8 validity. Raw controls are forbidden.
pub(super) struct Cursor<'a> {
    pub doc: &'a [u8],
    pub pos: usize,
}

impl<'a> Cursor<'a> {
    #[inline]
    pub fn skip(&mut self) {
        while matches!(self.doc.get(self.pos), Some(b' ' | b'\r' | b'\n' | b'\t')) {
            self.pos += 1;
        }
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

    pub fn string<const CHECK: bool>(&mut self) -> Option<Cow<'a, [u8]>> {
        let start = self.pos;
        if self.doc.get(start) != Some(&b'"') {
            return None;
        }
        let mut i = start + 1;
        let mut escaped = false;
        loop {
            if i - start > (1 << 20) + 1 {
                return None;
            }
            let at = i + memchr::memchr2(b'"', b'\\', self.doc.get(i..)?)?;
            if self.doc[at] == b'"' {
                if at - start > (1 << 20) + 1 {
                    return None;
                }
                let value = if escaped {
                    Cow::Owned(
                        serde_json::from_slice::<String>(&self.doc[start..=at])
                            .ok()?
                            .into_bytes(),
                    )
                } else {
                    let bytes = &self.doc[start + 1..at];
                    if CHECK && bytes.iter().any(|&b| b < 32) {
                        return None;
                    }
                    Cow::Borrowed(bytes)
                };
                self.pos = at + 1;
                return Some(value);
            }
            escaped = true;
            i = at + 2
        }
    }
}
