use std::borrow::Cow;

use url::Url;

use crate::url::normalize_media_url;

#[derive(Clone, Copy)]
pub(crate) struct Json<'a>(pub(crate) &'a [u8]);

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
        decode_str(&self.0[..end], esc)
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
    pub(crate) fn as_i64(self) -> Option<i64> {
        parse_num(self.0, false)
    }
    pub(crate) fn as_u64(self) -> Option<u64> {
        parse_num(self.0, false)
    }
    pub(crate) fn as_f64(self) -> Option<f64> {
        parse_num(self.0, true)
    }
    pub(crate) fn u32_or0(self) -> u32 {
        self.as_u64().map_or(0, |v| v.min(u32::MAX as u64) as u32)
    }

    pub(crate) fn as_scalar_str(self) -> Option<Cow<'a, str>> {
        self.as_str().or_else(|| {
            if self.0.starts_with(b"true") {
                Some(Cow::Borrowed("true"))
            } else if self.0.starts_with(b"false") {
                Some(Cow::Borrowed("false"))
            } else {
                std::str::from_utf8(num_tok(self.0)?)
                    .ok()
                    .map(Cow::Borrowed)
            }
        })
    }

    pub(crate) fn fields(self) -> impl Iterator<Item = (Cow<'a, str>, Self)> {
        let (b, mut pos, mut pend) = (self.0, if self.is_obj() { 1 } else { self.0.len() }, None);
        std::iter::from_fn(move || {
            let p = step(b, &mut pos, &mut pend)?;
            if b.get(p) != Some(&b'"') {
                pos = b.len();
                return None;
            }
            let (ke, esc) = scan_string(b, p)?;
            let key = decode_str(&b[p..ke], esc)?;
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

    #[inline]
    pub(crate) fn pick<const N: usize>(self, keys: &str) -> [Self; N] {
        let mut ks = [""; N];
        for (slot, k) in ks.iter_mut().zip(keys.split(' ')) {
            *slot = k;
        }
        let (mut out, mut rem) = ([Self::NONE; N], N);
        for (k, v) in self.fields() {
            if let Some(i) = (0..N).find(|&i| !out[i].is_some() && k == ks[i]) {
                out[i] = v;
                rem -= 1;
                if rem == 0 {
                    return out;
                }
            }
        }
        out
    }

    pub(crate) fn first(self) -> Self {
        self.elems().next().unwrap_or(Self::NONE)
    }
    pub(crate) fn get(self, key: &str) -> Self {
        self.fields()
            .find_map(|(k, v)| (k == key).then_some(v))
            .unwrap_or(Self::NONE)
    }
    pub(crate) fn str(self, key: &str) -> Option<Cow<'a, str>> {
        self.get(key).as_str()
    }
}

fn decode_str(raw: &[u8], esc: bool) -> Option<Cow<'_, str>> {
    if !esc {
        std::str::from_utf8(&raw[1..raw.len() - 1])
            .ok()
            .map(Cow::Borrowed)
    } else {
        serde_json::from_slice::<String>(raw).ok().map(Cow::Owned)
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

#[inline]
fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}
#[inline]
fn num_tok(b: &[u8]) -> Option<&[u8]> {
    let n = b
        .iter()
        .take_while(|c| c.is_ascii_digit() || b"-+.eE".contains(c))
        .count();
    (n > 0).then_some(&b[..n])
}
#[inline]
fn parse_num<T: std::str::FromStr>(b: &[u8], float: bool) -> Option<T> {
    let t = num_tok(b)?;
    let ok = float || !t.iter().any(|c| b".eE".contains(c));
    ok.then(|| std::str::from_utf8(t).ok()?.parse().ok())
        .flatten()
}
#[inline]
fn has_zero(x: u64) -> u64 {
    x.wrapping_sub(0x0101_0101_0101_0101) & !x & 0x8080_8080_8080_8080
}
#[inline]
fn splat(b: u8) -> u64 {
    0x0101_0101_0101_0101u64 * b as u64
}
#[inline]
fn pack_msb(x: u64) -> u8 {
    ((x >> 7).wrapping_mul(0x0102_0408_1020_4080) >> 56) as u8
}

pub(crate) fn find_bytes_anchored(hay: &[u8], needle: &[u8], anchor: usize) -> Option<usize> {
    let n = needle.len();
    if n == 0 || hay.len() < n {
        return None;
    }
    let (target, limit, mut base) = (needle[anchor], hay.len() - (n - anchor - 1), anchor);
    for chunk in hay[anchor..limit].as_chunks::<32>().0 {
        let mut hit = false;
        for &b in chunk {
            hit |= b == target;
        }
        if hit {
            for (k, &b) in chunk.iter().enumerate() {
                let s = base + k - anchor;
                if b == target && &hay[s..s + n] == needle {
                    return Some(s);
                }
            }
        }
        base += 32;
    }
    (base..limit)
        .find(|&i| hay[i] == target && &hay[i - anchor..i - anchor + n] == needle)
        .map(|i| i - anchor)
}

#[inline]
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
            b'\\' => {
                esc = true;
                i += 2;
            }
            _ => i += 1,
        }
    }
    None
}

#[inline]
fn skip_value(b: &[u8], start: usize) -> Option<usize> {
    match *b.get(start)? {
        b'"' => scan_string(b, start).map(|(e, _)| e),
        b'{' | b'[' => skip_compound(b, start),
        _ => {
            let mut i = start;
            while i < b.len() && !b",}] \t\r\n".contains(&b[i]) {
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
            let (ns, out) = if q == 0 {
                (s, if s { 0 } else { 0xFF })
            } else {
                let q8 = pack_msb(q);
                let mut sm = q8 ^ (q8 << 1);
                sm ^= sm << 2;
                sm ^= sm << 4;
                if s {
                    sm = !sm;
                }
                ((sm & 0x80) != 0, !sm)
            };
            let c = w & 0xDFDF_DFDF_DFDF_DFDF;
            let op = pack_msb(has_zero(c ^ splat(0x5B))) & out;
            let cl = pack_msb(has_zero(c ^ splat(0x5D))) & out;
            let closes = cl.count_ones() as usize;
            if d <= closes {
                break;
            }
            d = d + op.count_ones() as usize - closes;
            s = ns;
            i += 8;
        }
        let end = (i + 8).min(b.len());
        while i < end {
            match (b[i], s) {
                (b'"', _) => s = !s,
                (b'\\', true) => i += 1,
                (b'{' | b'[', false) => d += 1,
                (b'}' | b']', false) => {
                    d -= 1;
                    if d == 0 {
                        return Some(i + 1);
                    }
                }
                _ => {}
            }
            i += 1;
        }
    }
    None
}
