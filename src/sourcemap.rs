//! Source map (version 3) output: the mapping from positions in a generated file back to the
//! files it was built from, in the base64 VLQ form debuggers and stack-trace tools read.
//!
//! Columns are counted in UTF-16 code units, which is what JavaScript engines report.


/// Where a generated position came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Origin {
    pub source: u32,
    pub line: u32,
    pub column: u32,
    pub name: Option<u32>,
}

/// Where the mappings written so far leave off: each segment is written relative to the one
/// before, so this is what the next one needs to know.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Encoder {
    line: u32,
    last_column: u32,
    last_source: i64,
    last_origin_line: i64,
    last_origin_column: i64,
    last_name: i64,
    /// A segment has been written on the current line.
    started: bool,
    /// The previous segment on record says where the text came from (not `unmapped`).
    mapped: bool,
}

impl Encoder {
    /// Records that the text at (`line`, `column`) of the generated file starts at `origin`,
    /// or is generated code with no origin when that is `None`, writing the segment to `out`
    /// when `WRITE` (otherwise only the state moves on). Calls come in generated order.
    pub fn add<const WRITE: bool>(&mut self, out: &mut String, line: u32, column: u32, origin: Option<Origin>) {
        while self.line < line {
            if WRITE {
                out.push(';');
            }
            self.line += 1;
            self.last_column = 0;
            self.started = false;
        }
        // Text with no origin only needs saying after text that has one.
        if origin.is_none() && !self.mapped {
            return;
        }
        let mut segment = [0u8; 1 + 5 * MOST_DIGITS];
        let mut end = 0;
        if WRITE && self.started {
            segment[0] = b',';
            end = 1;
        }
        self.started = true;
        if WRITE {
            end = digits(&mut segment, end, column as i64 - self.last_column as i64);
        }
        self.last_column = column;
        match origin {
            None => self.mapped = false,
            Some(o) => {
                self.mapped = true;
                if WRITE {
                    end = digits(&mut segment, end, o.source as i64 - self.last_source);
                    end = digits(&mut segment, end, o.line as i64 - self.last_origin_line);
                    end = digits(&mut segment, end, o.column as i64 - self.last_origin_column);
                }
                self.last_source = o.source as i64;
                self.last_origin_line = o.line as i64;
                self.last_origin_column = o.column as i64;
                if let Some(name) = o.name {
                    if WRITE {
                        end = digits(&mut segment, end, name as i64 - self.last_name);
                    }
                    self.last_name = name as i64;
                }
            }
        }
        if WRITE {
            // SAFETY: base64 digits and a comma.
            out.push_str(unsafe { std::str::from_utf8_unchecked(&segment[..end]) });
        }
    }
}

/// The segments of one stretch of the generated file, written before it is known where the stretch before leaves off, and which numbers its
/// sources and names have in the map: here they have numbers of their own. What depends on those is put in at the end.
#[derive(Default)]
pub struct Stretch {
    /// The segments up to the first with an origin, not written yet: after that one, all but the numbers depends on this stretch alone.
    first: Vec<(u32, u32, Option<Origin>)>,
    text: String,
    /// The numbers left out of `text`, in order.
    gaps: Vec<Gap>,
    /// Where the segments so far leave off, with this stretch's own number of the source.
    encoder: Encoder,
    /// This stretch's own number of the last name.
    last_name: Option<u32>,
}

/// A number that belongs at `at` in the text of a `Stretch`.
struct Gap {
    at: u32,
    is_name: bool,
    number: u32,
}

impl Stretch {
    /// `segments`: about how many are to come.
    pub fn with_capacity(segments: usize) -> Stretch {
        Stretch { text: String::with_capacity(segments * 6), gaps: Vec::with_capacity(segments / 4), ..Stretch::default() }
    }

    /// Records one segment, like [`Encoder::add`].
    pub fn add(&mut self, line: u32, column: u32, origin: Option<Origin>) {
        let state = &mut self.encoder;
        // Every stretch starts out without an origin.
        if self.first.last().is_none_or(|(_, _, origin)| origin.is_none()) {
            self.first.push((line, column, origin));
            if let Some(o) = origin {
                *state = Encoder { line, last_column: column, last_source: o.source as i64, last_origin_line: o.line as i64, last_origin_column: o.column as i64, last_name: 0, started: true, mapped: true };
                self.last_name = o.name;
            }
            return;
        }
        while state.line < line {
            self.text.push(';');
            state.line += 1;
            state.last_column = 0;
            state.started = false;
        }
        if origin.is_none() && !state.mapped {
            return;
        }
        let mut segment = [0u8; 1 + 5 * MOST_DIGITS];
        let mut end = 0;
        if state.started {
            segment[0] = b',';
            end = 1;
        }
        state.started = true;
        end = digits(&mut segment, end, column as i64 - state.last_column as i64);
        state.last_column = column;
        state.mapped = origin.is_some();
        let mut name = None;
        if let Some(o) = origin {
            if o.source as i64 == state.last_source {
                end = digits(&mut segment, end, 0);
            } else {
                self.gaps.push(Gap { at: (self.text.len() + end) as u32, is_name: false, number: o.source });
                state.last_source = o.source as i64;
            }
            end = digits(&mut segment, end, o.line as i64 - state.last_origin_line);
            end = digits(&mut segment, end, o.column as i64 - state.last_origin_column);
            state.last_origin_line = o.line as i64;
            state.last_origin_column = o.column as i64;
            name = o.name;
        }
        // SAFETY: base64 digits and a comma.
        self.text.push_str(unsafe { std::str::from_utf8_unchecked(&segment[..end]) });
        if let Some(number) = name {
            self.gaps.push(Gap { at: self.text.len() as u32, is_name: true, number });
            self.last_name = name;
        }
    }

    /// Where the segments leave off, after what left off at `start`. `sources` and `names`: the numbers in the map of those this stretch uses.
    pub fn end(&self, start: Encoder, sources: &[u32], names: &[u32]) -> Encoder {
        let last_name = self.last_name.map_or(start.last_name, |n| names[n as usize] as i64);
        if self.first.last().is_some_and(|(_, _, origin)| origin.is_some()) {
            return Encoder { last_source: sources[self.encoder.last_source as usize] as i64, last_name, ..self.encoder };
        }
        let mut end = start;
        for &(line, column, _) in &self.first {
            end.add::<false>(&mut String::new(), line, column, None);
        }
        end
    }

    /// The segments as they stand in the map. The arguments are those of `end`.
    pub fn write(self, start: Encoder, sources: &[u32], names: &[u32]) -> String {
        let mut out = String::with_capacity(self.text.len() + self.gaps.len() * 3 + 64);
        let mut state = start;
        for (line, column, origin) in self.first {
            let origin = origin.map(|o| Origin { source: sources[o.source as usize], name: o.name.map(|n| names[n as usize]), ..o });
            state.add::<true>(&mut out, line, column, origin);
        }
        let mut from = 0;
        for Gap { at, is_name, number } in self.gaps {
            out.push_str(&self.text[from..at as usize]);
            from = at as usize;
            let (number, last) = if is_name { (names[number as usize], &mut state.last_name) } else { (sources[number as usize], &mut state.last_source) };
            let mut written = [0u8; 1 + 5 * MOST_DIGITS];
            let end = digits(&mut written, 0, number as i64 - *last);
            *last = number as i64;
            // SAFETY: base64 digits.
            out.push_str(unsafe { std::str::from_utf8_unchecked(&written[..end]) });
        }
        out.push_str(&self.text[from..]);
        out
    }
}

/// Below this many bytes of source text a map is written with the texts escaped in place; above it they are escaped side by side first.
pub const IN_PLACE_BYTES: usize = 8 << 20;

/// Collects the mappings of one generated file, in generated order.
#[derive(Default)]
pub struct Builder<'a> {
    pub sources: Vec<String>,
    pub contents: Vec<Option<std::borrow::Cow<'a, str>>>,
    /// Texts of sources that were already escaped for JSON (with their quotes), in place of `contents`.
    ready: Vec<Option<String>>,
    pub names: Vec<std::borrow::Cow<'a, str>>,
    name_index: crate::fxhash::FastMap<std::borrow::Cow<'a, str>, u32>,
    mappings: String,
    encoder: Encoder,
}

impl<'a> Builder<'a> {
    pub fn add_source(&mut self, path: String, content: Option<std::borrow::Cow<'a, str>>) -> u32 {
        self.sources.push(path);
        self.contents.push(content);
        self.ready.push(None);
        (self.sources.len() - 1) as u32
    }

    /// A source whose text was escaped ahead of time with [`escape_texts`]: it is written as it is.
    pub fn add_source_escaped(&mut self, path: String, escaped: String) -> u32 {
        self.sources.push(path);
        self.contents.push(None);
        self.ready.push(Some(escaped));
        (self.sources.len() - 1) as u32
    }

    pub fn add_name(&mut self, name: impl Into<std::borrow::Cow<'a, str>>) -> u32 {
        let name = name.into();
        if let Some(&i) = self.name_index.get(&name) {
            return i;
        }
        let i = self.names.len() as u32;
        self.names.push(name.clone());
        self.name_index.insert(name, i);
        i
    }

    /// Records one segment; see [`Encoder::add`].
    pub fn add(&mut self, line: u32, column: u32, origin: Option<Origin>) {
        self.encoder.add::<true>(&mut self.mappings, line, column, origin);
    }

    /// Takes segments written elsewhere by an encoder that started where this one left off and
    /// ended in `end`.
    pub fn append(&mut self, text: &str, end: Encoder) {
        self.mappings.push_str(text);
        self.encoder = end;
    }

    /// Where the segments so far leave off.
    pub fn state(&self) -> Encoder {
        self.encoder
    }

    /// The finished map as JSON. `file` is the generated file's name.
    pub fn finish(&self, file: &str) -> String {
        let mut out = self.head(file, self.mappings.len());
        out.push_str(&self.mappings);
        out.push_str("\"}");
        out
    }

    /// The map as JSON up to its mappings, which the caller appends (`mappings` is about how long they are) with a closing `"}`: it takes
    /// what the sources and names are, and can be written while the mappings are.
    pub fn head(&self, file: &str, mappings: usize) -> String {
        let mut out = self.sources_part(file, mappings);
        self.names_part(&mut out);
        out
    }

    /// The first part of `head`: the sources and their texts, which is most of a map. `room` is about how much is to follow.
    pub fn sources_part(&self, file: &str, room: usize) -> String {
        let size = self.contents.iter().flatten().map(|c| c.len() + 16).sum::<usize>() + self.ready.iter().flatten().map(|c| c.len() + 1).sum::<usize>() + room + 4096;
        let mut out = String::with_capacity(size);
        // Most of the time this takes is the system's, for memory that is written to for the first time.
        if size >= crate::reads::BIG {
            // SAFETY: nothing is written to the text, only its room is touched.
            crate::reads::ask_for_pages(unsafe { out.as_mut_vec() }, size);
        }
        out.push_str("{\"version\":3,\"file\":");
        out.push_str(&json_string(file));
        out.push_str(",\"sources\":[");
        for (i, s) in self.sources.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&json_string(s));
        }
        if self.contents.iter().any(|c| c.is_some()) || self.ready.iter().any(|r| r.is_some()) {
            out.push_str("],\"sourcesContent\":[");
            // Escaping the texts is most of the work for a big bundle: share it out (those escaped ahead of time are done).
            let texts: Vec<Option<&str>> = self.contents.iter().zip(&self.ready).map(|(c, r)| if r.is_some() { None } else { c.as_deref() }).collect();
            let total: usize = texts.iter().flatten().map(|t| t.len()).sum();
            if total < IN_PLACE_BYTES {
                // Escaped straight into the map: a copy made first would have to be made in memory the program has not touched yet, and on
                // a few megabytes that costs more than the escaping (3 GB/s) itself.
                for (i, text) in texts.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    match (self.ready[i].as_deref(), text) {
                        (Some(ready), _) => out.push_str(ready),
                        (None, Some(text)) => escape_into(&mut out, text),
                        (None, None) => out.push_str("null"),
                    }
                }
            } else {
                let escaped = escape_all(&texts);
                for (i, c) in escaped.iter().enumerate() {
                    if i > 0 {
                        out.push(',');
                    }
                    match (&self.ready[i], c) {
                        (Some(text), _) | (None, Some(text)) => out.push_str(text),
                        (None, None) => out.push_str("null"),
                    }
                }
            }
        }
        out
    }

    /// The same bytes as `sources_part`, given to `write` in parts of about `FULL` bytes that all use one buffer: it stays in the processor's cache,
    /// where megabytes in one text are memory the program has never touched.
    pub fn stream_sources<E>(&self, file: &str, mut write: impl FnMut(&[u8]) -> Result<(), E>) -> Result<(), E> {
        const FULL: usize = 128 << 10;
        const PART: usize = 32 << 10;
        let mut out = String::with_capacity(FULL + 3 * PART);
        out.push_str("{\"version\":3,\"file\":");
        out.push_str(&json_string(file));
        out.push_str(",\"sources\":[");
        for (i, s) in self.sources.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            escape_into(&mut out, s);
        }
        if self.contents.iter().any(Option::is_some) {
            out.push_str("],\"sourcesContent\":[");
            for (i, text) in self.contents.iter().enumerate() {
                if i > 0 {
                    out.push(',');
                }
                let Some(text) = text else {
                    out.push_str("null");
                    continue;
                };
                out.push('"');
                let mut rest: &str = text;
                while !rest.is_empty() {
                    let mut to = rest.len().min(PART);
                    while !rest.is_char_boundary(to) {
                        to += 1;
                    }
                    escape_text(&mut out, &rest[..to]);
                    rest = &rest[to..];
                    if out.len() >= FULL {
                        write(out.as_bytes())?;
                        out.clear();
                    }
                }
                out.push('"');
            }
        }
        write(out.as_bytes())
    }

    /// The rest of `head`, after `sources_part` of the same sources.
    pub fn names_part(&self, out: &mut String) {
        out.push_str("],\"names\":[");
        for (i, n) in self.names.iter().enumerate() {
            if i > 0 {
                out.push(',');
            }
            out.push_str(&json_string(n));
        }
        out.push_str("],");
        // Frames in dependencies are noise in a debugger's stack, so say which sources they are.
        let ignored: Vec<String> = self.sources.iter().enumerate().filter(|(_, s)| s.contains("node_modules/")).map(|(i, _)| i.to_string()).collect();
        if !ignored.is_empty() {
            out.push_str("\"x_google_ignoreList\":[");
            out.push_str(&ignored.join(","));
            out.push_str("],");
        }
        // Base64 digits, `,` and `;`: nothing to escape.
        out.push_str("\"mappings\":\"");
    }
}

const BASE64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

/// Appends `value` as a base64 variable-length quantity: five bits per digit, the lowest bit
/// of the first digit the sign, and the sixth bit of each digit saying more follow.
#[cfg(test)]
pub fn vlq(out: &mut String, value: i64) {
    let mut text = [0; 1 + 5 * MOST_DIGITS];
    let end = digits(&mut text, 0, value);
    out.push_str(std::str::from_utf8(&text[..end]).expect("digits"));
}

/// The digits of the difference of two `u32`: 33 bits and the sign.
const MOST_DIGITS: usize = 7;

/// `vlq` written to `text` at `at`. Says where it ends.
#[inline]
fn digits(text: &mut [u8; 1 + 5 * MOST_DIGITS], mut at: usize, value: i64) -> usize {
    let mut rest = value.unsigned_abs() << 1 | u64::from(value < 0);
    while rest > 31 {
        text[at] = BASE64[(rest & 31 | 32) as usize];
        at += 1;
        rest >>= 5;
    }
    text[at] = BASE64[rest as usize];
    at + 1
}

/// What each byte stands for in base64, or 0xFF.
const VALUES: [u8; 256] = {
    let mut values = [0xFF; 256];
    let mut i = 0;
    while i < 64 {
        values[BASE64[i] as usize] = i as u8;
        i += 1;
    }
    values
};

/// Reads one quantity written by `vlq`. `None`: that is not one, or one too big for any map.
pub fn read_vlq(text: &[u8], at: &mut usize) -> Option<i64> {
    let mut result = 0u64;
    let mut shift = 0;
    loop {
        let c = *text.get(*at)?;
        *at += 1;
        let digit = VALUES[c as usize] as u64;
        if digit > 63 || shift > 55 {
            return None;
        }
        result |= (digit & 31) << shift;
        shift += 5;
        if digit & 32 == 0 {
            break;
        }
    }
    let magnitude = (result >> 1) as i64;
    Some(if result & 1 == 1 { -magnitude } else { magnitude })
}

/// `json_string` of every text, on all cores when there is much to do; for starting early, beside other work.
pub fn escape_texts(texts: &[&str]) -> Vec<String> {
    let some: Vec<Option<&str>> = texts.iter().map(|t| Some(*t)).collect();
    escape_all(&some).into_iter().map(|t| t.expect("escaped")).collect()
}

/// `json_string` of every text that is there, on all cores when there is much to do.
fn escape_all(texts: &[Option<&str>]) -> Vec<Option<String>> {
    let total: usize = texts.iter().flatten().map(|t| t.len()).sum();
    // Starting a thread costs about as much as escaping a megabyte (3 GB/s for the scan, a few hundred microseconds for a cold thread
    // that has to be created, more on a busy machine): a thread is started for each 2 MB, not for each core.
    let workers = crate::par::workers().min(total >> 21);
    if workers < 2 || texts.len() < 2 {
        return texts.iter().map(|t| t.map(json_string)).collect();
    }
    crate::par::map_on(workers, texts.len(), |i| texts[i].map(json_string))
}

/// Where the last `sourceMappingURL=` of a text begins. Every module is looked through for it and few have it, so most bytes are stepped over: a
/// place where the comment could begin is only looked at when the byte there is one of its letters (Horspool's search, from the end).
fn last_url(text: &[u8]) -> Option<usize> {
    const WANTED: &[u8; 17] = b"sourceMappingURL=";
    /// By the byte at a place: how far before it the next place is.
    const BACK: [u8; 256] = {
        let mut back = [WANTED.len() as u8; 256];
        let mut i = WANTED.len() - 1;
        while i > 0 {
            back[WANTED[i] as usize] = i as u8;
            i -= 1;
        }
        back
    };
    let mut at = text.len().checked_sub(WANTED.len())?;
    loop {
        if text[at] == WANTED[0] && text[at..].starts_with(WANTED) {
            return Some(at);
        }
        at = at.checked_sub(BACK[text[at] as usize] as usize)?;
    }
}

const ONES: u64 = 0x0101_0101_0101_0101;
const HIGHS: u64 = 0x8080_8080_8080_8080;

/// The high bit of each byte of `x` that is zero. Bytes above the lowest such byte may be marked too.
#[cfg(not(target_arch = "x86_64"))]
fn zero_byte(x: u64) -> u64 {
    x.wrapping_sub(ONES) & !x & HIGHS
}

/// The high bit of each byte of `x` that is zero, and no other bit.
fn zero_bytes(x: u64) -> u64 {
    !(((x & !HIGHS) + !HIGHS) | x | !HIGHS)
}

/// Whether a JSON string may have to change this byte: a quote, a backslash, a control character or 0xE2 (the first byte of U+2028 and U+2029).
/// The lowest bit that is set tells of the first such byte of `word`.
#[cfg(not(target_arch = "x86_64"))]
fn special(word: u64) -> u64 {
    // A byte below 0x20 is a byte whose top three bits are zero.
    zero_byte(word ^ (ONES * 0x22)) | zero_byte(word ^ (ONES * 0x5C)) | zero_byte(word ^ (ONES * 0xE2)) | zero_byte(word & (ONES * 0xE0))
}

fn json_string(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 2);
    escape_into(&mut out, text);
    out
}

/// How many bytes `escape_into` looks at in one step.
const STEP: usize = if cfg!(target_arch = "x86_64") { 16 } else { 8 };

/// Copies the `STEP` bytes at `from` to `to`, and says how many of them come before the first that a JSON string may have to change.
///
/// # Safety
/// `STEP` bytes can be read at `from` and written at `to`.
#[inline]
unsafe fn copy_step(from: *const u8, to: *mut u8) -> usize {
    // SAFETY: as the caller says; every x86-64 processor has SSE2.
    #[cfg(target_arch = "x86_64")]
    unsafe {
        use std::arch::x86_64::*;
        let bytes = _mm_loadu_si128(from.cast());
        _mm_storeu_si128(to.cast(), bytes);
        let is = |b: u8| _mm_cmpeq_epi8(bytes, _mm_set1_epi8(b as i8));
        // Below 0x20: what is left of it when 0x1f is taken away, and never less than 0, is 0.
        let control = _mm_cmpeq_epi8(_mm_subs_epu8(bytes, _mm_set1_epi8(0x1f)), _mm_setzero_si128());
        let found = _mm_movemask_epi8(_mm_or_si128(_mm_or_si128(is(b'"'), is(b'\\')), _mm_or_si128(is(0xE2), control)));
        (found as u32 | 1 << STEP).trailing_zeros() as usize
    }
    // SAFETY: as the caller says.
    #[cfg(not(target_arch = "x86_64"))]
    unsafe {
        let word = from.cast::<u64>().read_unaligned();
        to.cast::<u64>().write_unaligned(word);
        (special(u64::from_le(word)).trailing_zeros() / 8) as usize
    }
}

/// `text` as a JSON string (with its quotes), appended to `out`.
fn escape_into(out: &mut String, text: &str) {
    out.push('"');
    escape_text(out, text);
    out.push('"');
}

/// What is between the quotes of `text` as a JSON string, appended to `out`.
fn escape_text(out: &mut String, text: &str) {
    out.reserve(text.len() + text.len() / 16 + 2);
    let bytes = text.as_bytes();
    // SAFETY: what is appended is `text`, whole, with some of its characters replaced by ASCII.
    let out = unsafe { out.as_mut_vec() };
    let mut i = 0;
    // Every step is copied before it is known how much of it stands for itself: source text has a line break or a tab every few words, and a copy
    // of just what is between two of them would cost more than looking for them.
    while i + STEP <= bytes.len() {
        if out.capacity() - out.len() < STEP {
            out.reserve(bytes.len() - i + STEP);
        }
        // SAFETY: there is a step left of `bytes`, and room for one in `out`, of which the part that is counted has been written.
        let plain = unsafe {
            let plain = copy_step(bytes.as_ptr().add(i), out.as_mut_ptr().add(out.len()));
            out.set_len(out.len() + plain);
            plain
        };
        i += plain;
        if plain < STEP {
            i += escape_one(out, bytes, i);
        }
    }
    while i < bytes.len() {
        i += escape_one(out, bytes, i);
    }
}

/// Appends what stands for the character at `at` in a JSON string, and says how many bytes that character has. (One of a character that stands for
/// itself: its other bytes do too.)
fn escape_one(out: &mut Vec<u8>, bytes: &[u8], at: usize) -> usize {
    match bytes[at] {
        b'\n' => out.extend_from_slice(b"\\n"),
        b'\t' => out.extend_from_slice(b"\\t"),
        b'"' => out.extend_from_slice(b"\\\""),
        b'\\' => out.extend_from_slice(b"\\\\"),
        b'\r' => out.extend_from_slice(b"\\r"),
        b @ 0..=0x1f => out.extend_from_slice(format!("\\u{b:04x}").as_bytes()),
        // U+2028 and U+2029 are E2 80 A8 and E2 80 A9.
        0xE2 if bytes.get(at + 1) == Some(&0x80) && matches!(bytes.get(at + 2), Some(0xA8 | 0xA9)) => {
            out.extend_from_slice(if bytes[at + 2] == 0xA8 { b"\\u2028" } else { b"\\u2029" });
            return 3;
        }
        b => out.push(b),
    }
    1
}

/// A source map that came with a file, read so that positions in that file can be traced
/// further back to what it was made from.
pub struct Input {
    segments: Vec<InputSegment>,
    /// Where the segments of each line end; a line begins where the one before ends.
    ends: Vec<u32>,
    /// Absolute-ish path and text (when the map or the disk has it) of each original file.
    pub sources: Vec<(String, Option<String>)>,
    pub names: Vec<String>,
}

#[derive(Clone, Copy)]
pub struct InputSegment {
    column: u32,
    /// `u32::MAX`: the segment says the text has no origin.
    pub source: u32,
    pub line: u32,
    pub origin_column: u32,
    pub name: Option<u32>,
}

impl Input {
    /// Whether `text` may name a map (see `find`).
    pub fn is_named(text: &str) -> bool {
        last_url(text.as_bytes()).is_some()
    }

    /// The map `text` (the source of the file at `path`) points to with a trailing
    /// `//# sourceMappingURL=` comment, if there is one and it can be read.
    pub fn find(path: &std::path::Path, text: &str) -> Option<Input> {
        let at = last_url(text.as_bytes())?;
        let before = text[..at].trim_end_matches([' ', '\t']);
        if !(before.ends_with("//#") || before.ends_with("//@")) {
            return None;
        }
        let url = text[at + "sourceMappingURL=".len()..].split_whitespace().next()?;
        let dir = path.parent()?;
        let (json, map_dir) = if let Some(data) = url.strip_prefix("data:") {
            let (head, body) = data.split_once(',')?;
            let bytes = if head.ends_with(";base64") { base64_decode(body)? } else { percent_decode(body) };
            (String::from_utf8(bytes).ok()?, dir.to_path_buf())
        } else {
            let file = dir.join(percent_decode_str(url));
            (std::fs::read_to_string(&file).ok()?, file.parent()?.to_path_buf())
        };
        let map = crate::json::Json::parse(&json).ok()?;
        let root = map.get("sourceRoot").and_then(|r| r.as_str()).unwrap_or("");
        let contents = map.get("sourcesContent").and_then(|c| c.as_array());
        let mut sources = Vec::new();
        // (`{ mappings: "" }` is how a plugin says its text is generated, and stands for no source.)
        let mappings = map.get("mappings")?.as_str()?;
        let listed = match map.get("sources").and_then(|s| s.as_array()) {
            Some(listed) => listed,
            None if mappings.is_empty() => &[],
            None => return None,
        };
        for (i, s) in listed.iter().enumerate() {
            let name = s.as_str().unwrap_or("");
            let file = map_dir.join(root).join(name);
            let content = contents.and_then(|c| c.get(i)).and_then(|c| c.as_str()).map(str::to_string).or_else(|| std::fs::read_to_string(&file).ok());
            sources.push((normalize(&file), content));
        }
        let names = map.get("names").and_then(|n| n.as_array()).map(|n| n.iter().map(|x| x.as_str().unwrap_or("").to_string()).collect()).unwrap_or_default();
        let (mut source, mut line, mut column, mut name) = (0i64, 0i64, 0i64, 0i64);
        // Most segments are about six characters with their comma.
        let mut segments = Vec::with_capacity(mappings.len() / 5);
        let mut ends = Vec::new();
        for group in mappings.split(';') {
            let mut generated = 0i64;
            for segment in group.split(',').filter(|g| !g.is_empty()) {
                let bytes = segment.as_bytes();
                let mut at = 0;
                let mut fields = [0i64; 5];
                let mut count = 0;
                while at < bytes.len() && count < 5 {
                    fields[count] = read_vlq(bytes, &mut at)?;
                    count += 1;
                }
                generated += fields[0];
                if count == 1 {
                    segments.push(InputSegment { column: generated as u32, source: u32::MAX, line: 0, origin_column: 0, name: None });
                    continue;
                }
                source += fields[1];
                line += fields[2];
                column += fields[3];
                let named = if count == 5 {
                    name += fields[4];
                    Some(name as u32)
                } else {
                    None
                };
                segments.push(InputSegment { column: generated as u32, source: source as u32, line: line as u32, origin_column: column as u32, name: named });
            }
            ends.push(segments.len() as u32);
        }
        Some(Input { segments, ends, sources, names })
    }

    /// The segment that starts at or before (`line`, `column`) on its line.
    pub fn lookup(&self, line: u32, column: u32) -> Option<InputSegment> {
        let end = *self.ends.get(line as usize)? as usize;
        let start = if line == 0 { 0 } else { self.ends[line as usize - 1] as usize };
        let segments = &self.segments[start..end];
        let i = segments.partition_point(|s| s.column <= column);
        segments.get(i.checked_sub(1)?).copied()
    }
}

fn normalize(path: &std::path::Path) -> String {
    let mut parts: Vec<std::path::Component> = Vec::new();
    for c in path.components() {
        match c {
            std::path::Component::ParentDir if matches!(parts.last(), Some(std::path::Component::Normal(_))) => {
                parts.pop();
            }
            std::path::Component::CurDir => {}
            c => parts.push(c),
        }
    }
    parts.iter().collect::<std::path::PathBuf>().display().to_string()
}

fn base64_decode(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut acc, mut bits) = (0u32, 0);
    for b in text.bytes() {
        if b == b'=' || b.is_ascii_whitespace() {
            continue;
        }
        let d = VALUES[b as usize] as u32;
        if d > 63 {
            return None;
        }
        acc = acc << 6 | d;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
            acc &= (1 << bits) - 1;
        }
    }
    Some(out)
}

fn percent_decode(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(v) = u8::from_str_radix(&text[i + 1..i + 3], 16) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    out
}

fn percent_decode_str(text: &str) -> String {
    String::from_utf8_lossy(&percent_decode(text)).into_owned()
}

/// `path` as seen from the directory `base`, with `/` separators: `../src/a.ts`.
pub fn relative(base: &std::path::Path, path: &std::path::Path) -> String {
    // Most files are below the folder, and then the rest of the path is the answer.
    #[cfg(not(windows))]
    if let (Some(base), Some(path)) = (base.to_str(), path.to_str()) {
        if let Some(rest) = path.strip_prefix(base).and_then(|rest| rest.strip_prefix('/')) {
            if !base.is_empty() && !rest.is_empty() && !rest.ends_with('/') && !rest.starts_with(['/', '.']) && !rest.contains("//") && !rest.contains("/.") {
                return rest.to_string();
            }
        }
    }
    relative_by_parts(base, path)
}

fn relative_by_parts(base: &std::path::Path, path: &std::path::Path) -> String {
    let base: Vec<_> = base.components().collect();
    let path_parts: Vec<_> = path.components().collect();
    // (On Windows no relative path leads to another drive.)
    if let (Some(std::path::Component::Prefix(one)), Some(std::path::Component::Prefix(other))) = (base.first(), path_parts.first()) {
        if one != other {
            return path.to_string_lossy().replace('\\', "/");
        }
    }
    let common = base.iter().zip(&path_parts).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = Vec::new();
    for _ in common..base.len() {
        parts.push("..".to_string());
    }
    for c in &path_parts[common..] {
        parts.push(c.as_os_str().to_string_lossy().into_owned());
    }
    parts.join("/")
}

/// How many UTF-16 units the text of `bytes` (UTF-8, whole characters) has: one for each byte that begins a character, and one more for a
/// character of four bytes. Minified code is one line, which every thread that traces a part of it counts from the start.
fn utf16_len(bytes: &[u8]) -> u32 {
    bytes.iter().map(|&b| u32::from(b & 0xC0 != 0x80) + u32::from(b >= 0xF0)).sum()
}

/// Line and UTF-16 column of byte offsets in one text. Asking in increasing order is cheap.
#[derive(Clone)]
pub struct Positions<'a> {
    text: &'a str,
    lines: std::sync::Arc<Lines>,
    /// The last answer, so the next question can continue from it.
    cache: (u32, usize, u32),
    /// The line the last offset was on.
    hint: usize,
    /// A part of the text, around the last offset for which one was looked for, that is all ASCII.
    clear: (u32, u32),
}

/// Where the lines of one text begin: what many [`Positions`] over the same text can share.
pub struct Lines {
    ascii: bool,
    starts: Vec<u32>,
    /// In a text that is not all ASCII: which eights of its bytes have some that are not, in order.
    wide: Vec<u32>,
}

/// Where the lines that begin inside `from..to` of `bytes` begin.
fn breaks(bytes: &[u8], from: usize, to: usize) -> Vec<u32> {
    let mut starts = Vec::with_capacity((to - from) / 32);
    let mut i = from;
    // The bytes that may be a line break, eight at a time.
    while i + 8 <= to {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().expect("eight bytes"));
        let mut found = zero_bytes(word ^ (ONES * 0x0A)) | zero_bytes(word ^ (ONES * 0x0D)) | zero_bytes(word ^ (ONES * 0xE2));
        while found != 0 {
            starts.extend(break_at(bytes, i + (found.trailing_zeros() / 8) as usize));
            found &= found - 1;
        }
        i += 8;
    }
    starts.extend((i..to).filter_map(|at| break_at(bytes, at)));
    starts
}

/// Where the next line begins, if a line break ends its line at `at`: for `\r\n` that is at the `\n`.
fn break_at(bytes: &[u8], at: usize) -> Option<u32> {
    match bytes[at] {
        b'\n' => Some(at as u32 + 1),
        b'\r' if bytes.get(at + 1) != Some(&b'\n') => Some(at as u32 + 1),
        // U+2028 and U+2029 are three bytes, E2 80 A8 and E2 80 A9.
        0xE2 if bytes.get(at + 1) == Some(&0x80) && matches!(bytes.get(at + 2), Some(0xA8 | 0xA9)) => Some(at as u32 + 3),
        _ => None,
    }
}

impl Lines {
    pub fn new(text: &str) -> Lines {
        let bytes = text.as_bytes();
        let mut line_starts = vec![0u32];
        // A part takes a tenth of a millisecond, many times what waking a thread for it does.
        let workers = crate::par::workers().min(bytes.len() >> 17);
        if workers < 2 {
            line_starts.extend(breaks(bytes, 0, bytes.len()));
        } else {
            // Parts of the text are scanned side by side. A cut never falls inside a character or
            // between the `\r` and `\n` of one line break.
            let mut cuts = vec![0usize];
            for k in 1..workers {
                let mut at = bytes.len() / workers * k;
                while at < bytes.len() && (!text.is_char_boundary(at) || bytes[at - 1] == b'\r') {
                    at += 1;
                }
                if at > *cuts.last().expect("cut") {
                    cuts.push(at);
                }
            }
            cuts.push(bytes.len());
            let parts: Vec<Vec<u32>> = crate::par::map(cuts.len() - 1, |k| breaks(bytes, cuts[k], cuts[k + 1]));
            for part in parts {
                line_starts.extend(part);
            }
        }
        let ascii = text.is_ascii();
        let wide = if ascii { Vec::new() } else { bytes.chunks(8).enumerate().filter(|(_, eight)| !eight.is_ascii()).map(|(i, _)| i as u32).collect() };
        Lines { ascii, starts: line_starts, wide }
    }
}

impl<'a> Positions<'a> {
    pub fn new(text: &'a str) -> Self {
        Self::with_lines(text, std::sync::Arc::new(Lines::new(text)))
    }

    /// Positions in `text` given where its lines begin (from [`Lines::new`] of the same text).
    pub fn with_lines(text: &'a str, lines: std::sync::Arc<Lines>) -> Self {
        Positions { text, lines, cache: (0, 0, 0), hint: 0, clear: (0, 0) }
    }

    /// (line, column) of `offset`, which must sit on a character boundary.
    pub fn at(&mut self, offset: u32) -> (u32, u32) {
        let starts = &self.lines.starts;
        let at = |line: usize| starts[line];
        let ends_after = |line: usize, offset: u32| line + 1 >= starts.len() || offset < starts[line + 1];
        // Offsets mostly come in increasing order: try the last line and the next one first.
        let line = if at(self.hint) <= offset && ends_after(self.hint, offset) {
            self.hint
        } else if self.hint + 1 < starts.len() && at(self.hint + 1) <= offset && ends_after(self.hint + 1, offset) {
            self.hint + 1
        } else {
            match starts.binary_search(&offset) {
                Ok(i) => i,
                Err(i) => i - 1,
            }
        };
        self.hint = line;
        let start = self.lines.starts[line];
        if self.lines.ascii || self.clear.0 <= start && offset <= self.clear.1 {
            return (line as u32, offset - start);
        }
        // Few characters of most texts that have some are not ASCII: a place with none between it and the start of its line needs no counting.
        let wide = &self.lines.wide;
        let next = wide.partition_point(|&eight| eight * 8 + 8 <= start);
        self.clear = (if next == 0 { 0 } else { wide[next - 1] * 8 + 8 }, wide.get(next).map_or(u32::MAX, |&eight| eight * 8));
        if offset <= self.clear.1 {
            return (line as u32, offset - start);
        }
        let (cached_offset, cached_line, cached_column) = self.cache;
        let (from, mut column) = if cached_line == line && cached_offset <= offset && cached_offset >= start { (cached_offset, cached_column) } else { (start, 0) };
        column += utf16_len(&self.text.as_bytes()[from as usize..offset as usize]);
        self.cache = (offset, line, column);
        (line as u32, column)
    }
}

#[cfg(test)]
mod tests {
    /// The one-byte-at-a-time answer the eight-bytes-at-a-time `json_string` must agree with.
    fn slow_json_string(text: &str) -> String {
        let mut out = String::from("\"");
        let mut chars = text.chars();
        while let Some(c) = chars.next() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\u{2028}' => out.push_str("\\u2028"),
                '\u{2029}' => out.push_str("\\u2029"),
                c if (c as u32) < 0x20 => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out.push('"');
        out
    }

    #[cfg(windows)]
    #[test]
    fn a_file_on_another_drive_has_its_whole_path() {
        let of = |base: &str, path: &str| relative(std::path::Path::new(base), std::path::Path::new(path));
        assert_eq!(of(r"D:\a\pack", r"C:\Users\b.js"), "C:/Users/b.js");
        assert_eq!(of(r"D:\a\pack", r"D:\a\b.js"), "../b.js");
    }

    #[test]
    fn the_last_url_is_found_wherever_it_stands() {
        let wanted = "sourceMappingURL=";
        // Letters of the comment, parts of it and nearly it, so that every step back is taken.
        let pieces = ["s", "so", "ource", "Map", "pp", "URL", "=", "L=", "sourceMappingURL", "ourceMappingURL=", "sourceMappingURL:", "x", "\n", "é", " ", wanted];
        let mut state = 0x9e37_79b9_u32;
        for round in 0..20_000 {
            let mut text = String::new();
            for _ in 0..(round % 23) {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                // Most texts have none.
                text.push_str(pieces[(state >> 16) as usize % (pieces.len() - usize::from(round % 3 != 0))]);
            }
            assert_eq!(super::last_url(text.as_bytes()), text.rfind(wanted), "{text:?}");
        }
    }

    #[test]
    fn json_string_agrees_with_the_slow_way_on_every_alignment() {
        let pieces = ["a", "bc", "\"", "\\", "\n", "\t", "\u{1}", "\u{1f}", "\u{20}", " ", "\u{2028}", "\u{2029}", "\u{2027}", "\u{20ac}", "é", "日本", "😀", "x=1;", "\u{7f}", "\u{e2}", "\u{80}"];
        let mut state = 0x9e37_79b9_u32;
        for round in 0..3000 {
            let mut text = String::new();
            for _ in 0..(round % 40) {
                state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                text.push_str(pieces[(state >> 16) as usize % pieces.len()]);
            }
            assert_eq!(json_string(&text), slow_json_string(&text), "{text:?}");
        }
    }

    use super::*;

    /// The text a byte at a time, as the format says it.
    fn escaped_slowly(text: &str) -> String {
        let mut out = String::from('"');
        for c in text.chars() {
            match c {
                '"' => out.push_str("\\\""),
                '\\' => out.push_str("\\\\"),
                '\n' => out.push_str("\\n"),
                '\r' => out.push_str("\\r"),
                '\t' => out.push_str("\\t"),
                '\0'..='\x1f' | '\u{2028}' | '\u{2029}' => out.push_str(&format!("\\u{:04x}", c as u32)),
                c => out.push(c),
            }
        }
        out + "\""
    }

    fn lines_slowly(text: &str) -> Vec<u32> {
        let mut starts = vec![0];
        for (at, c) in text.char_indices() {
            if matches!(c, '\n' | '\u{2028}' | '\u{2029}') || c == '\r' && !text[at + 1..].starts_with('\n') {
                starts.push((at + c.len_utf8()) as u32);
            }
        }
        starts
    }

    #[test]
    fn columns_count_utf16_units_whatever_stands_before_them() {
        let parts = ["plain words ", "x", "\n", "\r\n", "\u{e9}", "\u{20ac}", "\u{1f600}", "a longer run of plain text without anything else in it", "\u{2028}"];
        let mut seed = 11u32;
        for length in 0..300 {
            let mut text = String::new();
            while text.len() < length {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                text.push_str(parts[(seed >> 16) as usize % parts.len()]);
            }
            let starts = lines_slowly(&text);
            let mut offsets: Vec<usize> = text.char_indices().map(|(at, _)| at).chain([text.len()]).collect();
            // In order, and then jumping about.
            let mut jumps = offsets.clone();
            jumps.sort_by_key(|&at| (at * 7919) % 101);
            offsets.extend(jumps);
            let mut positions = Positions::new(&text);
            for at in offsets {
                let line = starts.partition_point(|&s| s as usize <= at) - 1;
                let column = text[starts[line] as usize..at].encode_utf16().count() as u32;
                assert_eq!(positions.at(at as u32), (line as u32, column), "{at} of {text:?}");
            }
        }
    }

    #[test]
    fn a_map_written_in_parts_is_the_same_map() {
        // Long enough for several parts, with characters of two to four bytes on the edges.
        let long: String = (0..60_000).map(|i| ["a", "\u{e9}", "\n", "\u{1f600}", "\"", "\u{20ac}", "word "][i * 31 % 7]).collect();
        for texts in [vec![], vec![Some(long.clone())], vec![Some(String::new()), None, Some(long.clone()), Some(long[..7].to_string())], vec![None, None]] {
            let mut builder = Builder::default();
            for (i, text) in texts.iter().enumerate() {
                builder.add_source(format!("src/{i}.js"), text.as_deref().map(std::borrow::Cow::Borrowed));
            }
            let mut parts = Vec::new();
            builder.stream_sources("out.js", |part| { parts.push(part.to_vec()); Ok::<_, ()>(()) }).unwrap();
            assert_eq!(String::from_utf8(parts.concat()).unwrap(), builder.sources_part("out.js", 0));
            assert!(parts.len() > 1 || texts.iter().flatten().all(|t| t.len() < 1000));
        }
    }

    #[test]
    fn texts_of_every_kind_are_escaped_and_their_lines_found() {
        let parts = ["a", "word", "\n", "\r", "\r\n", "\t\t", "\"", "\\", "\u{1}", "\u{1f}", " ", "\u{7f}", "\u{2028}", "\u{2029}", "\u{2027}", "\u{e2}", "\u{20ac}", "\u{1f600}", "a longer run of plain text"];
        let mut seed = 7u32;
        for length in 0..400 {
            let mut text = String::new();
            while text.len() < length {
                seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12345);
                text.push_str(parts[(seed >> 16) as usize % parts.len()]);
            }
            let mut out = String::new();
            escape_into(&mut out, &text);
            assert_eq!(out, escaped_slowly(&text));
            assert_eq!(Lines::new(&text).starts, lines_slowly(&text), "{text:?}");
        }
    }

    #[test]
    fn vlq_round_trips_and_matches_the_spec() {
        let mut s = String::new();
        for v in [0, 1, -1, 15, 16, -16, 123, -12345, 1 << 20] {
            vlq(&mut s, v);
        }
        let mut at = 0;
        for v in [0, 1, -1, 15, 16, -16, 123, -12345, 1 << 20] {
            assert_eq!(read_vlq(s.as_bytes(), &mut at), Some(v));
        }
        // Known encodings from the specification's examples.
        let mut s = String::new();
        vlq(&mut s, 0);
        vlq(&mut s, 1);
        vlq(&mut s, -1);
        vlq(&mut s, 16);
        assert_eq!(s, "ACDgB");
    }

    #[test]
    fn a_stretch_written_on_its_own_is_the_text_and_state_walking_makes() {
        // A small generator: lines that go up now and then, segments with and without an origin or a name, and some left out.
        let mut seed = 7u32;
        let mut next = move |n: u32| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed % n
        };
        for round in 0..20_000 {
            let mut start = Encoder::default();
            let mut line = 0;
            // The first run makes the state that the second starts from.
            for _ in 0..2 {
                let count = next(7) as usize;
                let mut column = 0;
                let segments: Vec<Option<(u32, u32, Option<Origin>)>> = (0..count)
                    .map(|_| {
                        line += u32::from(next(4) == 0) * (1 + next(2));
                        column += 1 + next(9);
                        let origin = (next(3) > 0).then(|| Origin { source: next(3), line: next(50), column: next(50), name: (next(3) == 0).then(|| next(9)) });
                        (next(6) > 0).then_some((line, column, origin))
                    })
                    .collect();
                let mut walked = start;
                let mut text = String::new();
                for (line, column, origin) in segments.iter().flatten() {
                    walked.add::<true>(&mut text, *line, *column, *origin);
                }
                // The stretch has numbers of its own for the sources and names, in the order it uses them.
                let (mut sources, mut names) = (Vec::new(), Vec::new());
                let own = |list: &mut Vec<u32>, n: u32| {
                    list.iter().position(|&m| m == n).unwrap_or_else(|| {
                        list.push(n);
                        list.len() - 1
                    }) as u32
                };
                let mut stretch = Stretch::with_capacity(count);
                for (line, column, origin) in segments.iter().flatten() {
                    let origin = origin.map(|o| Origin { source: own(&mut sources, o.source), name: o.name.map(|n| own(&mut names, n)), ..o });
                    stretch.add(*line, *column, origin);
                }
                assert_eq!(stretch.end(start, &sources, &names), walked, "round {round}: {segments:?} from {start:?}");
                assert_eq!(stretch.write(start, &sources, &names), text, "round {round}: {segments:?} from {start:?}");
                start = walked;
            }
        }
    }

    #[test]
    fn a_path_below_the_folder_is_the_one_its_parts_make() {
        let bases = ["/a/b", "/a/b/", "/a", "/", "", "a", "/a/./b", "/a//b", "/a/b/.."];
        let paths = ["/a/b/c.js", "/a/b", "/a/b/", "/a/bc/d.js", "/a/b/c/d.js", "/a/b//c.js", "/a/b/./c.js", "/a/b/../c.js", "/a/b/.c/d.js", "/a/b/c/", "/a/b/c/.", "/a/b/é/ü.js", "/x/y.js", "a/b.js", "b.js", ""];
        for base in bases {
            for path in paths {
                let (base, path) = (std::path::Path::new(base), std::path::Path::new(path));
                assert_eq!(relative(base, path), relative_by_parts(base, path), "{path:?} from {base:?}");
            }
        }
    }

    #[test]
    fn utf16_units_are_counted_from_the_bytes() {
        let text = "aé€𝒳\u{10FFFF}\u{2028}z\u{7FF}\u{800}\u{FFFF}\u{10000}".repeat(5);
        for (i, _) in text.char_indices() {
            assert_eq!(utf16_len(&text.as_bytes()[..i]) as usize, text[..i].encode_utf16().count());
        }
    }

    #[test]
    fn columns_count_utf16_units() {
        let text = "ab\n\u{1F600}x\u{e9}y\r\nz";
        let mut p = Positions::new(text);
        assert_eq!(p.at(0), (0, 0));
        assert_eq!(p.at(3), (1, 0));
        // After the emoji (4 bytes, 2 units).
        assert_eq!(p.at(7), (1, 2));
        // After `x`, then after `é` (2 bytes, 1 unit).
        assert_eq!(p.at(8), (1, 3));
        assert_eq!(p.at(10), (1, 4));
        let z = text.find('z').unwrap() as u32;
        assert_eq!(p.at(z), (2, 0));
        // Going back works too.
        assert_eq!(p.at(7), (1, 2));
    }

    #[test]
    fn unmapped_text_is_only_written_after_mapped_text() {
        let mut b = Builder::default();
        b.add_source("a.js".to_string(), None);
        b.add(0, 0, None);
        b.add(0, 2, Some(Origin { source: 0, line: 0, column: 0, name: None }));
        b.add(0, 5, None);
        b.add(0, 9, None);
        b.add(1, 0, None);
        let json = b.finish("out.js");
        assert!(json.contains("\"mappings\":\"EAAA,G;"), "{json}");
        assert!(json.contains("\"names\":[]"));
    }

    #[test]
    fn sources_escaped_ahead_of_time_read_the_same_as_those_escaped_at_the_end() {
        let texts = ["a \"quoted\"\nline\t\\", "plain", "\u{2028}"];
        let escaped = escape_texts(&texts);
        let mut late = Builder::default();
        let mut early = Builder::default();
        for (i, text) in texts.iter().enumerate() {
            late.add_source(format!("s{i}.js"), Some(std::borrow::Cow::Borrowed(*text)));
            // The middle one is mixed in the other way: escaped late.
            if i == 1 {
                early.add_source(format!("s{i}.js"), Some(std::borrow::Cow::Borrowed(*text)));
            } else {
                early.add_source_escaped(format!("s{i}.js"), escaped[i].clone());
            }
        }
        assert_eq!(late.finish("o.js"), early.finish("o.js"));
        assert!(late.finish("o.js").contains("\\u2028"));
    }
}
