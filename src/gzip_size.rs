//! How many bytes a text takes with gzip, without making the compressed text: what the choice between two spellings of the same style sheet
//! is made by (`css_order`). It counts what zlib writes at its highest level, to the byte: matches found through chains of the places where the
//! same three bytes stood, each put off by one byte while the next place has a longer one, and Huffman codes made anew for every 16,383 symbols.

const WINDOW: usize = 1 << 15;
const MIN_MATCH: usize = 3;
const MAX_MATCH: usize = 258;
const HASH_BITS: u32 = 15;
/// How far back a match may start: what zlib leaves for the text it reads ahead.
const MAX_DISTANCE: usize = WINDOW - MAX_MATCH - MIN_MATCH - 1;
/// A match of three bytes from further back than this costs more than the bytes.
const TOO_FAR: usize = 4096;
const CHAIN: usize = 4096;
const GOOD: usize = 32;
const BLOCK: usize = (1 << 14) - 1;

const LENGTH_BASE: [u16; 29] = [3, 4, 5, 6, 7, 8, 9, 10, 11, 13, 15, 17, 19, 23, 27, 31, 35, 43, 51, 59, 67, 83, 99, 115, 131, 163, 195, 227, 258];
const LENGTH_EXTRA: [u8; 29] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 1, 1, 2, 2, 2, 2, 3, 3, 3, 3, 4, 4, 4, 4, 5, 5, 5, 5, 0];
const CODE_ORDER: [usize; 19] = [16, 17, 18, 0, 8, 7, 9, 6, 10, 5, 11, 4, 12, 3, 13, 2, 14, 1, 15];

/// The nodes of the biggest tree: a leaf for each of 286 symbols and what joins them.
const NODES: usize = 2 * 286 + 1;

fn hash(at: &[u8]) -> usize {
    ((at[0] as usize) << 10 ^ (at[1] as usize) << 5 ^ at[2] as usize) & ((1 << HASH_BITS) - 1)
}

fn length_code(length: usize) -> usize {
    LENGTH_BASE.partition_point(|&base| base as usize <= length) - 1
}

/// The code of a distance and how many extra bits follow it.
fn distance_code(distance: usize) -> (usize, u32) {
    let d = (distance - 1) as u32;
    if d < 4 {
        return (d as usize, 0);
    }
    let top = 31 - d.leading_zeros();
    ((2 * top + (d >> (top - 1) & 1)) as usize, top - 1)
}

/// Room for the search, kept between texts.
pub struct Sizer {
    head: Vec<u32>,
    previous: Vec<u32>,
}

/// The symbols of one block, counted.
struct Block {
    literals: [u32; 286],
    distances: [u32; 30],
    extra: u64,
    symbols: usize,
    bytes: usize,
}

impl Block {
    fn new() -> Block {
        Block { literals: [0; 286], distances: [0; 30], extra: 0, symbols: 0, bytes: 0 }
    }

    /// How many bits the block takes, starting at bit `at` of the output.
    fn bits(&mut self, at: u64) -> u64 {
        self.literals[256] = 1;
        let (literal_lengths, literal_last, literal_bits) = code_lengths(&self.literals, 15);
        let (distance_lengths, distance_last, distance_bits) = code_lengths(&self.distances, 15);
        // The lengths of the codes are written with codes of their own.
        let mut codes = [0u32; 19];
        let mut extra = 0u64;
        for lengths in [&literal_lengths[..=literal_last], &distance_lengths[..=distance_last]] {
            run_lengths(lengths, |code, bits| {
                codes[code] += 1;
                extra += bits;
            });
        }
        let (code_lengths_of_codes, _, bits_of_codes) = code_lengths(&codes, 7);
        let sent = CODE_ORDER.iter().rposition(|&c| code_lengths_of_codes[c] != 0).unwrap_or(0).max(3) + 1;
        let dynamic = 3 + 14 + 3 * sent as u64 + bits_of_codes + extra + literal_bits + distance_bits + self.extra;
        let fixed_of = |symbol: usize| match symbol {
            0..=143 => 8,
            144..=255 => 9,
            256..=279 => 7,
            _ => 8,
        };
        let fixed = 3 + self.literals.iter().enumerate().map(|(s, &n)| n as u64 * fixed_of(s)).sum::<u64>() + 5 * self.distances.iter().map(|&n| n as u64).sum::<u64>() + self.extra;
        // (In whole bytes, as zlib compares them; a tie goes to the fixed codes, and to the text as it is before either.)
        let (dynamic_bytes, fixed_bytes) = ((dynamic + 7) >> 3, (fixed + 7) >> 3);
        let least = dynamic_bytes.min(fixed_bytes);
        if self.bytes as u64 + 4 <= least && self.bytes < 1 << 16 {
            let start = (at + 3).next_multiple_of(8);
            return start + 32 + 8 * self.bytes as u64 - at;
        }
        if fixed_bytes == least { fixed } else { dynamic }
    }
}

/// How a list of code lengths is written: calls `sent` with the code of each run and its extra bits.
fn run_lengths(lengths: &[u8], mut sent: impl FnMut(usize, u64)) {
    let mut i = 0;
    let mut previous = u8::MAX;
    while i < lengths.len() {
        let length = lengths[i];
        let (most, least) = if length == 0 { (138, 3) } else if length == previous { (6, 3) } else { (7, 4) };
        let run = lengths[i..].iter().take(most).take_while(|&&l| l == length).count();
        if run < least {
            for _ in 0..run {
                sent(length as usize, 0);
            }
        } else if length == 0 {
            if run <= 10 { sent(17, 3) } else { sent(18, 7) }
        } else {
            if length != previous {
                sent(length as usize, 0);
            }
            sent(16, 2);
        }
        previous = length;
        i += run;
    }
}

/// The lengths of the Huffman codes of `counts`, none longer than `most`, the last symbol that has one, and the bits all symbols take. The
/// tree is built as zlib does it, whose choice among equal ones shows in how the lengths are written.
fn code_lengths<const N: usize>(counts: &[u32; N], most: usize) -> ([u8; N], usize, u64) {
    // How often a node is used, and in the lowest byte how deep the tree below it is: that decides between two used as often.
    let mut rank = [0u64; NODES];
    let (mut parent, mut lengths) = ([0u16; NODES], [0u8; NODES]);
    let (mut heap, mut size) = ([0u16; NODES], 0);
    let mut last = 0;
    for (s, &n) in counts.iter().enumerate() {
        if n != 0 {
            rank[s] = (n as u64) << 8;
            heap[size] = s as u16;
            size += 1;
            last = s;
        }
    }
    // At least two codes, also when one symbol or none is used.
    while size < 2 {
        let s = if size > 0 && last < 2 { last + 1 } else { 0 };
        if s >= last {
            last = s;
        }
        rank[s] = 1 << 8;
        heap[size] = s as u16;
        size += 1;
    }
    fn sift(heap: &mut [u16], mut k: usize, rank: &[u64; NODES]) {
        let v = heap[k];
        loop {
            let mut j = 2 * k + 1;
            if j >= heap.len() {
                break;
            }
            if j + 1 < heap.len() && rank[heap[j + 1] as usize] <= rank[heap[j] as usize] {
                j += 1;
            }
            if rank[v as usize] <= rank[heap[j] as usize] {
                break;
            }
            heap[k] = heap[j];
            k = j;
        }
        heap[k] = v;
    }
    for k in (0..size / 2).rev() {
        sift(&mut heap[..size], k, &rank);
    }
    // The nodes in the order they came off the heap: the root is the last.
    let (mut order, mut taken) = ([0u16; NODES], 0);
    let mut node = N;
    while size >= 2 {
        let a = heap[0] as usize;
        size -= 1;
        heap[0] = heap[size];
        sift(&mut heap[..size], 0, &rank);
        let b = heap[0] as usize;
        order[taken] = a as u16;
        order[taken + 1] = b as u16;
        taken += 2;
        rank[node] = ((rank[a] >> 8) + (rank[b] >> 8)) << 8 | ((rank[a] & 0xff).max(rank[b] & 0xff) + 1);
        parent[a] = node as u16;
        parent[b] = node as u16;
        heap[0] = node as u16;
        node += 1;
        sift(&mut heap[..size], 0, &rank);
    }
    let mut by_length = [0usize; 17];
    let mut overflow = 0i32;
    for &n in order[..taken].iter().rev() {
        let n = n as usize;
        let mut l = lengths[parent[n] as usize] as usize + 1;
        if l > most {
            l = most;
            overflow += 1;
        }
        lengths[n] = l as u8;
        if n < N {
            by_length[l] += 1;
        }
    }
    if overflow > 0 {
        while overflow > 0 {
            let mut l = most - 1;
            while by_length[l] == 0 {
                l -= 1;
            }
            by_length[l] -= 1;
            by_length[l + 1] += 2;
            by_length[most] -= 1;
            overflow -= 2;
        }
        // The longest codes go to the least used symbols, in the order they came off the heap.
        let mut leaves = order[..taken].iter().map(|&n| n as usize).filter(|&n| n < N);
        for l in (1..=most).rev() {
            for _ in 0..by_length[l] {
                lengths[leaves.next().expect("a leaf for each length")] = l as u8;
            }
        }
    }
    let mut out = [0u8; N];
    out.copy_from_slice(&lengths[..N]);
    let bits = counts.iter().zip(&out).map(|(&n, &l)| n as u64 * l as u64).sum();
    (out, last, bits)
}

impl Default for Sizer {
    fn default() -> Sizer {
        Sizer { head: vec![0; 1 << HASH_BITS], previous: Vec::new() }
    }
}

impl Sizer {
    /// The size of `text` with gzip, its header and check sum of 18 bytes with it.
    pub fn size(&mut self, text: &[u8]) -> usize {
        self.previous.clear();
        self.previous.resize(text.len(), 0);
        let mut bits = 0u64;
        let mut block = Block::new();
        let mut started = 0;
        let (mut held, mut held_length, mut held_distance) = (false, MIN_MATCH - 1, 0usize);
        let mut at = 0;
        let end = text.len();
        // Places are kept plus one: 0 is none.
        macro_rules! note {
            ($i:expr) => {{
                let i = $i;
                let h = hash(&text[i..]);
                let first = self.head[h];
                self.previous[i] = first;
                self.head[h] = i as u32 + 1;
                first as usize
            }};
        }
        while at < end {
            let first = if at + MIN_MATCH <= end { note!(at) } else { 0 };
            let (before_length, before_distance) = (held_length, held_distance);
            let (mut length, mut distance) = (MIN_MATCH - 1, 0);
            // (Nothing is matched with the very first byte: its place means none to zlib.)
            if first > 1 && before_length < MAX_MATCH && at + 1 - first <= MAX_DISTANCE {
                let most = (end - at).min(MAX_MATCH);
                let mut chain = if before_length >= GOOD { CHAIN / 4 } else { CHAIN };
                let mut best = before_length;
                let mut place = first;
                let limit = at.saturating_sub(MAX_DISTANCE);
                loop {
                    let from = place - 1;
                    if best < most && text[from + best] == text[at + best] && text[from] == text[at] {
                        let same = text[from..].iter().zip(&text[at..at + most]).take_while(|(a, b)| a == b).count();
                        if same > best {
                            best = same;
                            distance = at - from;
                            if same >= most {
                                break;
                            }
                        }
                    }
                    place = self.previous[from] as usize;
                    chain -= 1;
                    if chain == 0 || place <= limit + 1 {
                        break;
                    }
                }
                if distance != 0 {
                    length = best;
                    if length == MIN_MATCH && distance > TOO_FAR {
                        length = MIN_MATCH - 1;
                    }
                }
            }
            held_length = length;
            held_distance = distance;
            let mut full = false;
            if before_length >= MIN_MATCH && length <= before_length {
                // The one from the byte before is as good.
                let code = length_code(before_length);
                let (far, far_bits) = distance_code(before_distance);
                block.literals[257 + code] += 1;
                block.distances[far] += 1;
                block.extra += LENGTH_EXTRA[code] as u64 + far_bits as u64;
                block.symbols += 1;
                full = block.symbols == BLOCK;
                let to = at - 1 + before_length;
                at += 1;
                while at < to {
                    if at + MIN_MATCH <= end {
                        note!(at);
                    }
                    at += 1;
                }
                held = false;
                held_length = MIN_MATCH - 1;
                if full {
                    block.bytes = at - started;
                }
            } else if held {
                block.literals[text[at - 1] as usize] += 1;
                block.symbols += 1;
                full = block.symbols == BLOCK;
                if full {
                    block.bytes = at - started;
                }
                at += 1;
            } else {
                held = true;
                at += 1;
            }
            if full {
                started += block.bytes;
                bits += block.bits(bits);
                block = Block::new();
            }
        }
        if held {
            block.literals[text[end - 1] as usize] += 1;
            block.symbols += 1;
        }
        block.bytes = end - started;
        bits += block.bits(bits);
        // Only what this text put there is wiped: the table is much longer than most.
        for w in text.windows(MIN_MATCH) {
            self.head[hash(w)] = 0;
        }
        18 + bits.div_ceil(8) as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What `gzip.compress(text, 9, mtime=0)` of Python (zlib) makes of the same texts.
    #[test]
    fn sizes_are_those_of_zlib() {
        let mut sizer = Sizer::default();
        let mut lines = String::new();
        for i in 0..4000 {
            lines.push_str(&format!("a{}{{color:#{:03x};margin:{}px}}", i % 977, i * 7919 % 4096, i * 31 % 113));
        }
        let mixed: Vec<u8> = (0..70_000u32).map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8).collect();
        for (text, size) in [(&b""[..], 20), (b"a", 21), (b"ab", 22), (b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", 23), (b"a{color:red;display:flex}b{color:red;display:flex}", 48), (lines.as_bytes(), 24_883), (&mixed, 3095)] {
            assert_eq!(sizer.size(text), size);
        }
        // The table is as it was before.
        assert_eq!(sizer.size(b"a{color:red;display:flex}b{color:red;display:flex}"), 48);
    }
}
