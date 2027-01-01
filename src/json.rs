use std::borrow::Cow;
use url::Url;

use crate::url::normalize_media_url;

#[derive(Clone, Copy)]
pub(crate) struct Json<'a>(pub(crate) &'a [u8]);

pub(crate) const fn count_keys(s: &str) -> usize {
    let (b, mut i, mut n) = (s.as_bytes(), 0, 1);
    while i < b.len() {
        n += (b[i] == b' ') as usize;
        i += 1;
    }
    n
}

pub(crate) const fn split_keys<const N: usize>(s: &'static str) -> ([&'static [u8]; N], u64) {
    let (b, mut ks, mut mask, mut i, mut k) = (s.as_bytes(), [b"".as_slice(); N], 0u64, 0, 0);
    while k < N {
        let st = i;
        while i < b.len() && b[i] != b' ' {
            i += 1;
        }
        let len = i - st;
        ks[k] = b.split_at(i).0.split_at(st).1;
        mask |= 1u64 << if len < 63 { len } else { 63 };
        i += (i < b.len()) as usize;
        k += 1;
    }
    (ks, mask)
}

macro_rules! pick {
    ($j:expr, $s:literal) => {{
        const N: usize = crate::json::count_keys($s);
        const SPEC: ([&[u8]; N], u64) = crate::json::split_keys::<N>($s);
        $j.pick_spec(&SPEC.0, SPEC.1)
    }};
}
pub(crate) use pick;

impl<'a> Json<'a> {
    pub(crate) const NONE: Self = Self(b"");

    pub(crate) fn parse_object(b: &'a [u8]) -> Option<Self> {
        let mut e = b.len();
        while e > 0 && b[e - 1].is_ascii_whitespace() {
            e -= 1;
        }
        let s = &b[skip_ws(b, 0)..e];
        (s.first() == Some(&b'{') && s.last() == Some(&b'}')).then_some(Self(s))
    }
    pub(crate) fn from_object_prefix(b: &'a [u8]) -> Option<Self> {
        let s = &b[skip_ws(b, 0)..];
        (s.first() == Some(&b'{')).then_some(Self(s))
    }
    pub(crate) fn is_some(self) -> bool {
        !self.0.is_empty()
    }
    pub(crate) fn is_obj(self) -> bool {
        self.0.first() == Some(&b'{')
    }
    pub(crate) fn is_arr(self) -> bool {
        self.0.first() == Some(&b'[')
    }
    pub(crate) fn obj(self) -> Option<Self> {
        self.is_obj().then_some(self)
    }
    pub(crate) fn or(self, o: Self) -> Self {
        if self.is_some() { self } else { o }
    }
    pub(crate) fn as_str(self) -> Option<Cow<'a, str>> {
        if self.0.first() != Some(&b'"') {
            return None;
        }
        let (end, esc) = scan_string(self.0, 0)?;
        if !esc {
            std::str::from_utf8(&self.0[1..end - 1])
                .ok()
                .map(Cow::Borrowed)
        } else {
            unescape_str(&self.0[1..end - 1]).map(Cow::Owned)
        }
    }
    pub(crate) fn trimmed(self) -> String {
        self.as_str().as_deref().unwrap_or("").trim().to_owned()
    }
    pub(crate) fn non_empty(self) -> Option<String> {
        self.as_str().filter(|s| !s.is_empty()).map(Cow::into_owned)
    }
    pub(crate) fn media(self, base: &Url, allow: fn(&str) -> bool) -> Option<String> {
        normalize_media_url(&self.as_str()?, base, allow)
    }
    pub(crate) fn as_u64(self) -> Option<u64> {
        let (mut n, mut i) = (0u64, 0);
        while let Some(&c) = self.0.get(i)
            && c.is_ascii_digit()
        {
            n = n.checked_mul(10)?.checked_add((c - b'0') as u64)?;
            i += 1;
        }
        (i > 0 && !self.0.get(i).is_some_and(|c| b".eE".contains(c))).then_some(n)
    }
    pub(crate) fn as_i64(self) -> Option<i64> {
        let (neg, r) = self
            .0
            .strip_prefix(b"-")
            .map_or((false, self.0), |r| (true, r));
        let u = Self(r).as_u64()?;
        match (neg, u) {
            (false, _) => i64::try_from(u).ok(),
            (true, 0x8000_0000_0000_0000) => Some(i64::MIN),
            (true, _) => i64::try_from(u).ok().map(|v| -v),
        }
    }
    pub(crate) fn as_f64(self) -> Option<f64> {
        std::str::from_utf8(num_tok(self.0)?).ok()?.parse().ok()
    }
    pub(crate) fn u32_or0(self) -> u32 {
        self.as_u64().map_or(0, |v| v.min(u32::MAX as u64) as u32)
    }
    pub(crate) fn as_scalar_str(self) -> Option<Cow<'a, str>> {
        self.as_str().or_else(|| {
            let s = if self.0.starts_with(b"true") {
                "true"
            } else if self.0.starts_with(b"false") {
                "false"
            } else {
                std::str::from_utf8(num_tok(self.0)?).ok()?
            };
            Some(Cow::Borrowed(s))
        })
    }
    pub(crate) fn fields_raw(self) -> impl Iterator<Item = (Cow<'a, [u8]>, Self)> {
        let (b, mut pos, mut pend) = (self.0, if self.is_obj() { 1 } else { self.0.len() }, None);
        std::iter::from_fn(move || {
            let p = step(b, &mut pos, &mut pend)?;
            if b.get(p) != Some(&b'"') {
                pos = b.len();
                return None;
            }
            let (ke, esc) = scan_string(b, p)?;
            let key = if !esc {
                Cow::Borrowed(&b[p + 1..ke - 1])
            } else {
                Cow::Owned(unescape_str(&b[p + 1..ke - 1])?.into_bytes())
            };
            let c = skip_ws(b, ke);
            let vs = (b.get(c) == Some(&b':')).then(|| skip_ws(b, c + 1))?;
            if vs >= b.len() {
                pos = b.len();
                return None;
            }
            pend = Some(vs);
            Some((key, Self(&b[vs..])))
        })
    }
    pub(crate) fn fields(self) -> impl Iterator<Item = (Cow<'a, str>, Self)> {
        self.fields_raw().filter_map(|(k, v)| match k {
            Cow::Borrowed(b) => Some((Cow::Borrowed(std::str::from_utf8(b).ok()?), v)),
            Cow::Owned(b) => Some((Cow::Owned(String::from_utf8(b).ok()?), v)),
        })
    }
    pub(crate) fn elems(self) -> impl Iterator<Item = Self> {
        let (b, mut pos, mut pend) = (self.0, if self.is_arr() { 1 } else { self.0.len() }, None);
        std::iter::from_fn(move || {
            let p = step(b, &mut pos, &mut pend)?;
            if p >= b.len() || b[p] == b']' {
                pos = b.len();
                return None;
            }
            pend = Some(p);
            Some(Self(&b[p..]))
        })
    }
    #[inline(always)]
    pub(crate) fn pick_spec<const N: usize>(self, ks: &[&[u8]; N], mask: u64) -> [Self; N] {
        let (mut out, mut rem) = ([Self::NONE; N], N);
        for (k, v) in self.fields_raw() {
            let kb = k.as_ref();
            if (mask >> kb.len().min(63)) & 1 == 0 {
                continue;
            }
            for i in 0..N {
                if !out[i].is_some() && kb == ks[i] {
                    out[i] = v;
                    rem -= 1;
                    if rem == 0 {
                        return out;
                    }
                    break;
                }
            }
        }
        out
    }
    pub(crate) fn first(self) -> Self {
        self.elems().next().unwrap_or(Self::NONE)
    }
    pub(crate) fn get(self, key: &str) -> Self {
        let kb = key.as_bytes();
        self.fields_raw()
            .find_map(|(k, v)| (k.as_ref() == kb).then_some(v))
            .unwrap_or(Self::NONE)
    }
    pub(crate) fn str(self, key: &str) -> Option<Cow<'a, str>> {
        self.get(key).as_str()
    }
}

fn step(b: &[u8], pos: &mut usize, pend: &mut Option<usize>) -> Option<usize> {
    if let Some(vs) = pend.take() {
        *pos = skip_value(b, vs)?;
    }
    let p = skip_ws(b, *pos);
    Some(if b.get(p) == Some(&b',') {
        skip_ws(b, p + 1)
    } else {
        p
    })
}
fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}
fn num_tok(b: &[u8]) -> Option<&[u8]> {
    let n = b
        .iter()
        .take_while(|c| c.is_ascii_digit() || b"-+.eE".contains(c))
        .count();
    (n > 0).then_some(&b[..n])
}
fn has_zero(x: u64) -> u64 {
    x.wrapping_sub(0x0101_0101_0101_0101) & !x & 0x8080_8080_8080_8080
}
fn splat(b: u8) -> u64 {
    0x0101_0101_0101_0101u64 * b as u64
}
fn pack_msb(x: u64) -> u8 {
    ((x >> 7).wrapping_mul(0x0102_0408_1020_4080) >> 56) as u8
}

pub(crate) fn find_bytes_anchored(hay: &[u8], needle: &[u8], anchor: usize) -> Option<usize> {
    let n = needle.len();
    if n < 2 || hay.len() < n {
        return None;
    }
    let (t0, t1) = (needle[anchor], needle[anchor + 1]);
    let limit = hay.len() - (n - anchor - 1);
    let (c0, r0) = hay[anchor..limit].as_chunks::<64>();
    let c1 = hay[anchor + 1..limit + 1].as_chunks::<64>().0;
    for (idx, (a, b)) in c0.iter().zip(c1).enumerate() {
        let mut hit = 0u8;
        for k in 0..64 {
            hit |= ((a[k] == t0) & (b[k] == t1)) as u8;
        }
        if hit != 0 {
            for k in 0..64 {
                let s = idx * 64 + k;
                if a[k] == t0 && b[k] == t1 && &hay[s..s + n] == needle {
                    return Some(s);
                }
            }
        }
    }
    let base = limit - r0.len();
    let ok =
        |i: usize| hay[i] == t0 && hay[i + 1] == t1 && &hay[i - anchor..i - anchor + n] == needle;
    (base..limit).find(|&i| ok(i)).map(|i| i - anchor)
}

fn unescape_str(b: &[u8]) -> Option<String> {
    let (mut out, mut i) = (String::with_capacity(b.len()), 0);
    while i < b.len() {
        let s = i;
        while i < b.len() && b[i] != b'\\' {
            i += 1;
        }
        if i > s {
            out.push_str(std::str::from_utf8(&b[s..i]).ok()?);
        }
        if i >= b.len() {
            break;
        }
        let esc = *b.get(i + 1)?;
        i += 2;
        match esc {
            b'"' | b'\\' | b'/' => out.push(esc as char),
            b'b' => out.push('\x08'),
            b'f' => out.push('\x0C'),
            b'n' => out.push('\n'),
            b'r' => out.push('\r'),
            b't' => out.push('\t'),
            b'u' => {
                let hex = |at: usize| {
                    u16::from_str_radix(std::str::from_utf8(b.get(at..at + 4)?).ok()?, 16).ok()
                };
                let u1 = hex(i)?;
                i += 4;
                let cp = if (0xD800..=0xDBFF).contains(&u1) {
                    if b.get(i..i + 2) != Some(b"\\u") {
                        return None;
                    }
                    let u2 = hex(i + 2)?;
                    if !(0xDC00..=0xDFFF).contains(&u2) {
                        return None;
                    }
                    i += 6;
                    0x10000 + (((u1 as u32 - 0xD800) << 10) | (u2 as u32 - 0xDC00))
                } else {
                    u1 as u32
                };
                out.push(char::from_u32(cp)?);
            }
            _ => return None,
        }
    }
    Some(out)
}

fn scan_string(b: &[u8], start: usize) -> Option<(usize, bool)> {
    let (mut i, mut esc) = (start + 1, false);
    while i < b.len() {
        #[cfg(target_endian = "little")]
        while i + 8 <= b.len() {
            let w = u64::from_ne_bytes(b[i..i + 8].try_into().unwrap());
            let m = has_zero(w ^ splat(b'"')) | has_zero(w ^ splat(b'\\'));
            if m == 0 {
                i += 8;
            } else {
                i += (m.trailing_zeros() >> 3) as usize;
                break;
            }
        }
        match *b.get(i)? {
            b'"' => return Some((i + 1, esc)),
            b'\\' => (esc, i) = (true, i + 2),
            _ => i += 1,
        }
    }
    None
}

fn skip_value(b: &[u8], start: usize) -> Option<usize> {
    match *b.get(start)? {
        b'"' => scan_string(b, start).map(|(e, _)| e),
        b'{' | b'[' => skip_compound(b, start),
        _ => {
            let mut i = start;
            while i < b.len() && !matches!(b[i], b',' | b'}' | b']' | b' ' | b'\t' | b'\r' | b'\n')
            {
                i += 1;
            }
            (i > start).then_some(i)
        }
    }
}

fn skip_compound(b: &[u8], start: usize) -> Option<usize> {
    let (mut d, mut i, mut s) = (1usize, start + 1, false);
    while i < b.len() {
        #[cfg(target_endian = "little")]
        while i + 8 <= b.len() {
            let w = u64::from_ne_bytes(b[i..i + 8].try_into().unwrap());
            let q = has_zero(w ^ splat(b'"'));
            if (s || q != 0) && has_zero(w ^ splat(b'\\')) != 0 {
                break;
            }
            if q == 0 && s {
                i += 8;
                if i + 72 <= b.len() {
                    let w2 = u64::from_ne_bytes(b[i..i + 8].try_into().unwrap());
                    if (has_zero(w2 ^ splat(b'"')) | has_zero(w2 ^ splat(b'\\'))) == 0 {
                        i += 8;
                        for ch in b[i..].as_chunks::<64>().0 {
                            let mut hit = 0u8;
                            for &c in ch {
                                hit |= ((c == b'"') | (c == b'\\')) as u8;
                            }
                            if hit != 0 {
                                break;
                            }
                            i += 64;
                        }
                    }
                }
                continue;
            }
            let (ns, out) = if q == 0 {
                (false, 0xFF)
            } else {
                let q8 = pack_msb(q);
                let mut sm = q8 ^ (q8 << 1);
                sm ^= sm << 2;
                sm ^= sm << 4;
                sm ^= 0u8.wrapping_sub(s as u8);
                ((sm & 0x80) != 0, !sm)
            };
            let c = w & 0xDFDF_DFDF_DFDF_DFDF;
            let (opm, clm) = (has_zero(c ^ splat(0x5B)), has_zero(c ^ splat(0x5D)));
            if (opm | clm) != 0 {
                let (op, cl) = (pack_msb(opm) & out, pack_msb(clm) & out);
                let closes = cl.count_ones() as usize;
                if d <= closes {
                    break;
                }
                d = d + op.count_ones() as usize - closes;
            }
            (s, i) = (ns, i + 8);
        }
        let end = (i + 8).min(b.len());
        while i < end {
            match (b[i], s) {
                (b'"', _) => s = !s,
                (b'\\', true) => i += 1,
                (b'{' | b'[', false) => d += 1,
                (b'}' | b']', false) if d == 1 => return Some(i + 1),
                (b'}' | b']', false) => d -= 1,
                _ => {}
            }
            i += 1;
        }
    }
    None
}
