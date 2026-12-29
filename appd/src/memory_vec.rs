//! Deterministic local float32 embedding vectorizer and Reciprocal Rank Fusion (RRF)
//! for single-file hybrid memory retrieval.
//!
//! Pure Rust, zero external dependencies, zero network calls. Each memory note is mapped
//! to an L2-normalized [`DIM`]-dimensional `f32` vector using signed feature hashing over
//! normalized word tokens (with camelCase / snake_case splitting) and boundary-padded
//! character 3-grams and 4-grams. Closeness is of spelling and word form (typos, plurals,
//! camelCase), not of meaning: this is not a language-model embedding.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::hash::Hash;

use serde::Serialize;

/// Fixed embedding dimension stored as little-endian `f32` BLOBs (`DIM * 4 = 1024` bytes).
pub const DIM: usize = 256;

const _: () = assert!(DIM.is_power_of_two());

/// Standard Reciprocal Rank Fusion smoothing constant.
pub const RRF_K: f64 = 60.0;

/// Weight of the text-match list in [`rrf_fuse`].
///
/// The weights, `MIN_VECTOR_SIMILARITY`, `SCORE_STEP` and `PHRASE_BONUS` (both in `store.rs`) were
/// chosen on `appd/tests/fixtures/memory_eval.json` (62 queries over 51 notes; the test
/// `memory_search_ranking_holds_its_measured_recall_per_query_kind` prints the table).
///
/// What is guaranteed: recency never reorders notes that a text or vector score tells apart.
/// Its weight is below one rank step of the deepest list (checked by a test), so a note in a
/// better score bucket of the text list, or of the vector list, outranks one in a worse bucket
/// however much newer the worse one is. Recency orders notes whose scores are equal after
/// rounding (pinned first, then newest). It is not guaranteed that the text list beats the
/// vector list: a note better in one and worse in the other is decided by the weights below.
///
/// Mean reciprocal rank (MRR) per query kind, with recall@10 in brackets when below 1.0 (recall@5
/// and @10 are 1.0 for every kind at the chosen values). Text weight 1; each row changes one
/// value from the chosen one (vector 0.5, recency 1e-6, step 0.05, phrase bonus 0.2, floor 0.18):
///
/// | choice                          | exact | typo           | word form      | recent |
/// |---------------------------------|-------|----------------|----------------|--------|
/// | BEFORE (recency as multiplier)  | 0.769 | 1.000          | 0.700 (r 0.70) | 0.725  |
/// | chosen                          | 1.000 | 1.000          | 0.833          | 0.703  |
/// | recency weight 0.5              | 0.907 | 0.900          | 0.733          | 0.758  |
/// | recency weight 1                | 0.852 | 0.900          | 0.717          | 0.775  |
/// | vector weight 1                 | 0.917 | 1.000          | 0.833          | 0.703  |
/// | text weight 2                   | 1.000 | 1.000          | 0.833          | 0.703  |
/// | step 0.02                       | 1.000 | 1.000          | 0.850          | 0.640  |
/// | step 0.2                        | 0.972 | 1.000          | 0.833          | 0.658  |
/// | phrase bonus 0                  | 0.907 | 1.000          | 0.833          | 0.703  |
/// | phrase bonus 0.4                | 1.000 | 1.000          | 0.833          | 0.703  |
/// | floor 0.10                      | 1.000 | 1.000          | 0.833          | 0.720  |
/// | floor 0.14                      | 1.000 | 1.000          | 0.833          | 0.720  |
/// | floor 0.22 (old)                | 1.000 | 1.000          | 0.700 (r 0.70) | 0.703  |
/// | floor 0.28                      | 1.000 | 0.800 (r 0.80) | 0.400 (r 0.40) | 0.770  |
/// | floor 0.34                      | 1.000 | 0.500 (r 0.50) | 0.300 (r 0.30) | 0.870  |
/// | floor 0.40                      | 0.944 | 0.300 (r 0.30) | 0.300 (r 0.30) | 0.870  |
///
/// Multi-word queries score 1.000 in every row down to floor 0.28. The four `ambiguous` queries
/// (one word that several notes legitimately match; every such note is relevant) score MRR 0.875,
/// recall@5 0.958, recall@10 1.000 at the chosen values; they were not swept. A recency weight of 0.5 or
/// 1 lifts the one-word `recent` queries a little (0.76 to 0.78) but costs exact matches (0.85
/// to 0.91), which is the bug this fixes. Vector weight 0.5 keeps a typo-friendly vector from
/// outvoting a phrase match (exact 0.917 at weight 1); the vector list still finds every typo
/// and word form. The floor 0.18 is the highest that keeps word-form recall@10 at 1.0 (0.7 at
/// 0.22).
pub const RRF_WEIGHT_LEXICAL: f64 = 1.0;
/// Weight of the vector list in [`rrf_fuse`].
pub const RRF_WEIGHT_VECTOR: f64 = 0.5;
/// Weight of the recency list (pinned notes first, then newest) in [`rrf_fuse`]. Far below one
/// rank step of any other list, so it only orders notes whose scores are tied.
pub const RRF_WEIGHT_RECENCY: f64 = 1e-6;

/// Minimum cosine similarity required for a vector-only candidate to enter fusion,
/// filtering out low-similarity noise on unrelated queries. Chosen with the weights above.
pub const MIN_VECTOR_SIMILARITY: f32 = 0.18;

const FNV_OFFSET: u64 = 0xcbf2_9ce4_8422_2325;
const FNV_PRIME: u64 = 0x0000_0100_0000_01b3;

const WORD_WEIGHT: f32 = 1.2;
const TRIGRAM_WEIGHT: f32 = 1.0;
const FOURGRAM_WEIGHT: f32 = 1.2;

/// Cap unique tokens embedded per note so pathological inputs remain sub-millisecond.
const MAX_UNIQUE_TOKENS: usize = 2_048;

/// High-frequency English glue words excluded from embeddings when content tokens exist.
/// Kept strictly sorted for binary search.
const STOPWORDS: &[&str] = &[
    "about", "also", "an", "and", "are", "as", "at", "be", "been", "being", "but", "by", "can",
    "could", "did", "do", "does", "done", "for", "from", "had", "has", "have", "he", "her", "here",
    "his", "how", "if", "in", "into", "is", "it", "its", "just", "may", "me", "my", "no", "not",
    "of", "on", "only", "onto", "or", "our", "out", "she", "should", "so", "some", "than", "that",
    "the", "their", "them", "then", "there", "they", "this", "to", "too", "up", "very", "was",
    "we", "were", "what", "when", "where", "which", "while", "who", "will", "with", "would", "you",
    "your",
];

/// Which retrieval signals matched a memory note.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum MatchKind {
    Hybrid,
    Lexical,
    /// Found only by the vector: a near match in spelling or word form, not in meaning.
    Fuzzy,
}

/// One fused item returned by [`rrf_fuse`].
#[derive(Clone, Debug, PartialEq)]
pub struct RrfEntry<K> {
    pub key: K,
    pub score: f64,
    pub match_kind: MatchKind,
    pub lexical_rank: Option<usize>,
    pub vector_rank: Option<usize>,
}

/// Deterministic 64-bit FNV-1a hash with a SplitMix64 avalanche finalizer.
fn hash64(domain: u8, bytes: &[u8]) -> u64 {
    let mut h = FNV_OFFSET ^ u64::from(domain);
    h = h.wrapping_mul(FNV_PRIME);
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(FNV_PRIME);
    }
    h ^= h >> 30;
    h = h.wrapping_mul(0xbf58_476d_1ce4_e5b9);
    h ^= h >> 27;
    h = h.wrapping_mul(0x94d0_49bb_1331_11eb);
    h ^ (h >> 31)
}

#[inline]
fn signed_bucket(domain: u8, bytes: &[u8]) -> (usize, f32) {
    let h = hash64(domain, bytes);
    let bucket = (h as usize) & (DIM - 1);
    let sign = if (h >> 63) == 0 { 1.0_f32 } else { -1.0_f32 };
    (bucket, sign)
}

fn is_stopword(token: &str) -> bool {
    STOPWORDS.binary_search(&token).is_ok()
}

/// Splits `text` into lowercased normalized tokens, breaking on punctuation/underscores as well
/// as camelCase and PascalCase boundaries.
pub fn extract_tokens(text: &str) -> Vec<String> {
    let mut all = Vec::new();
    let mut run = Vec::new();

    let flush_run = |run: &mut Vec<char>, out: &mut Vec<String>| {
        if run.is_empty() {
            return;
        }
        let mut start = 0usize;
        for i in 1..run.len() {
            let prev = run[i - 1];
            let curr = run[i];
            let next_lower = run.get(i + 1).is_some_and(|c| c.is_lowercase());
            let camel_boundary = curr.is_uppercase()
                && (prev.is_lowercase()
                    || prev.is_ascii_digit()
                    || (prev.is_uppercase() && next_lower));
            if camel_boundary {
                push_normalized_token(&run[start..i], out);
                start = i;
            }
        }
        push_normalized_token(&run[start..], out);
        run.clear();
    };

    for ch in text.chars() {
        if ch.is_alphanumeric() {
            run.push(ch);
        } else {
            flush_run(&mut run, &mut all);
        }
    }
    flush_run(&mut run, &mut all);

    let filtered: Vec<String> = all
        .iter()
        .filter(|t| !is_stopword(t.as_str()))
        .cloned()
        .collect();
    if filtered.is_empty() { all } else { filtered }
}

fn push_normalized_token(chars: &[char], out: &mut Vec<String>) {
    if chars.is_empty() {
        return;
    }
    let token: String = chars.iter().flat_map(|c| c.to_lowercase()).collect();
    // Drop single-letter ASCII fragments while keeping non-ASCII characters (e.g. CJK).
    if token.chars().count() >= 2 || !token.is_ascii() {
        out.push(token);
    }
}

/// Computes an L2-normalized [`DIM`]-dimensional local embedding for `text`.
///
/// Returns an all-zero vector when `text` contains no indexable tokens.
pub fn embed_text(text: &str) -> Vec<f32> {
    let tokens = extract_tokens(text);
    if tokens.is_empty() {
        return vec![0.0; DIM];
    }

    // Use BTreeMap so floating-point accumulation order is bit-exact deterministic.
    let mut freqs: BTreeMap<String, u32> = BTreeMap::new();
    for tok in tokens {
        if freqs.len() >= MAX_UNIQUE_TOKENS && !freqs.contains_key(&tok) {
            continue;
        }
        *freqs.entry(tok).or_insert(0) += 1;
    }

    let mut vec = vec![0.0_f32; DIM];
    let mut padded = Vec::new();
    let mut gram = String::new();

    for (tok, count) in &freqs {
        let tf = 1.0_f32 + (*count as f32).ln();

        let (bucket, sign) = signed_bucket(1, tok.as_bytes());
        vec[bucket] += sign * WORD_WEIGHT * tf;

        padded.clear();
        padded.push('^');
        padded.extend(tok.chars());
        padded.push('$');

        if padded.len() >= 3 {
            let n3 = (padded.len() - 2) as f32;
            let w3 = TRIGRAM_WEIGHT * tf / n3.sqrt();
            for win in padded.windows(3) {
                gram.clear();
                for &c in win {
                    gram.push(c);
                }
                let (b, s) = signed_bucket(3, gram.as_bytes());
                vec[b] += s * w3;
            }
        }

        if padded.len() >= 4 {
            let n4 = (padded.len() - 3) as f32;
            let w4 = FOURGRAM_WEIGHT * tf / n4.sqrt();
            for win in padded.windows(4) {
                gram.clear();
                for &c in win {
                    gram.push(c);
                }
                let (b, s) = signed_bucket(4, gram.as_bytes());
                vec[b] += s * w4;
            }
        }
    }

    l2_normalize(&mut vec);
    vec
}

/// Computes an L2-normalized embedding for one piece of a memory note (see [`chunk_note`]) from
/// the note's file name (without `.md`) and the piece.
pub fn embed_note(name: &str, piece: &str) -> Vec<f32> {
    embed_text(&format!("{}\n{piece}", note_stem(name)))
}

fn note_stem(name: &str) -> &str {
    name.strip_suffix(".md").unwrap_or(name)
}

/// A piece of a note is about this many characters at most.
const CHUNK_CHARS: usize = 1_200;
/// The end of one piece that starts the next, so a sentence at a cut is whole in one of them.
const CHUNK_OVERLAP: usize = 150;
/// Most characters of one paragraph kept whole, so that the overlap and a separator before it
/// still fit in [`CHUNK_CHARS`].
const UNIT_CHARS: usize = CHUNK_CHARS - CHUNK_OVERLAP - 2;

/// Cuts `s` into runs of at most `max` characters, at whitespace unless a word is longer than `max`.
fn split_at_words(mut s: &str, max: usize) -> Vec<&str> {
    let mut out = Vec::new();
    while let Some((end, _)) = s.char_indices().nth(max) {
        let cut = s[..end]
            .rfind(char::is_whitespace)
            .filter(|&i| i > 0)
            .unwrap_or(end);
        out.push(s[..cut].trim());
        s = s[cut..].trim_start();
    }
    if !s.is_empty() {
        out.push(s);
    }
    out
}

/// The last [`CHUNK_OVERLAP`] characters of `piece`, from the start of a word.
fn overlap_tail(piece: &str) -> &str {
    let Some((start, _)) = piece.char_indices().rev().nth(CHUNK_OVERLAP - 1) else {
        return "";
    };
    let tail = &piece[start..];
    if piece[..start].ends_with(char::is_whitespace) {
        return tail;
    }
    // Cut inside a word: begin after the next whitespace, or have no overlap if there is none.
    tail.find(char::is_whitespace)
        .map_or("", |i| tail[i..].trim_start())
}

/// Cuts a note into the pieces that each get a vector of their own, so that a query about one
/// part of a long note is not diluted by the rest.
///
/// Front matter is dropped. The body is split at headings and blank lines into paragraphs, and
/// paragraphs are packed into pieces of about [`CHUNK_CHARS`] characters; a paragraph longer
/// than that is cut at word boundaries. Each piece after the first starts with the last
/// [`CHUNK_OVERLAP`] characters of the one before. A note under [`CHUNK_CHARS`] characters is one
/// piece. A note with no body is one piece, its name.
pub fn chunk_note(name: &str, text: &str) -> Vec<String> {
    let body = proto::memory::parse_frontmatter(text).body.trim();
    if body.is_empty() {
        return vec![note_stem(name).to_owned()];
    }
    if body.chars().count() <= CHUNK_CHARS {
        return vec![body.to_owned()];
    }

    let mut paragraphs: Vec<String> = Vec::new();
    let mut open: Vec<&str> = Vec::new();
    for line in body.lines().chain(std::iter::once("")) {
        let line = line.trim_end();
        if (line.is_empty() || line.starts_with('#')) && !open.is_empty() {
            paragraphs.push(open.join("\n"));
            open.clear();
        }
        if !line.is_empty() {
            open.push(line);
        }
    }

    let mut pieces: Vec<String> = Vec::new();
    let mut piece = String::new();
    // Whether `piece` holds more than the overlap carried from the one before.
    let mut fresh = false;
    for paragraph in &paragraphs {
        for unit in split_at_words(paragraph, UNIT_CHARS) {
            if fresh && piece.chars().count() + 2 + unit.chars().count() > CHUNK_CHARS {
                let tail = overlap_tail(&piece).to_owned();
                pieces.push(std::mem::replace(&mut piece, tail));
                fresh = false;
            }
            if !piece.is_empty() {
                piece.push_str(if fresh { "\n\n" } else { "\n" });
            }
            piece.push_str(unit);
            fresh = true;
        }
    }
    if fresh {
        pieces.push(piece);
    }
    pieces
}

fn l2_normalize(vec: &mut [f32]) {
    let norm_sq: f64 = vec.iter().map(|&x| f64::from(x) * f64::from(x)).sum();
    if norm_sq <= 0.0 || !norm_sq.is_finite() {
        vec.fill(0.0);
        return;
    }
    let inv_norm = (1.0 / norm_sq.sqrt()) as f32;
    for v in vec.iter_mut() {
        *v *= inv_norm;
    }
}

/// Returns `true` when `vec` contains at least one non-zero finite component.
pub fn is_nonzero(vec: &[f32]) -> bool {
    vec.iter().any(|&v| v != 0.0 && v.is_finite())
}

/// Serializes a float32 slice as compact little-endian bytes for SQLite `BLOB` storage.
pub fn encode_f32_le(vec: &[f32]) -> Vec<u8> {
    let mut out = Vec::with_capacity(vec.len() * 4);
    for &v in vec {
        out.extend_from_slice(&v.to_le_bytes());
    }
    out
}

/// Cosine similarity of `query` and a stored little-endian `f32` BLOB, computed in place without
/// decoding into a vector. `None` for a BLOB of another length or with a non-finite component.
pub fn cosine_with_blob(query: &[f32], blob: &[u8]) -> Option<f32> {
    if query.is_empty() || blob.len() != query.len() * 4 {
        return None;
    }
    let (mut dot, mut norm_a, mut norm_b) = (0.0_f64, 0.0_f64, 0.0_f64);
    for (&x, chunk) in query.iter().zip(blob.chunks_exact(4)) {
        let y = f32::from_le_bytes([chunk[0], chunk[1], chunk[2], chunk[3]]);
        if !y.is_finite() {
            return None;
        }
        let (xf, yf) = (f64::from(x), f64::from(y));
        dot += xf * yf;
        norm_a += xf * xf;
        norm_b += yf * yf;
    }
    let denom = (norm_a * norm_b).sqrt();
    if denom <= 0.0 || !denom.is_finite() {
        return Some(0.0);
    }
    Some((dot / denom).clamp(-1.0, 1.0) as f32)
}

/// Cosine similarity between two equal-length float32 vectors in `[-1.0, 1.0]`.
/// Returns `0.0` for empty, mismatched, or zero-norm inputs.
pub fn cosine_similarity(a: &[f32], b: &[f32]) -> f32 {
    if a.len() != b.len() || a.is_empty() {
        return 0.0;
    }
    let mut dot = 0.0_f64;
    let mut norm_a = 0.0_f64;
    let mut norm_b = 0.0_f64;
    for (&x, &y) in a.iter().zip(b.iter()) {
        let xf = f64::from(x);
        let yf = f64::from(y);
        dot += xf * yf;
        norm_a += xf * xf;
        norm_b += yf * yf;
    }
    let denom = (norm_a * norm_b).sqrt();
    if denom <= 0.0 || !denom.is_finite() {
        return 0.0;
    }
    (dot / denom).clamp(-1.0, 1.0) as f32
}

/// Competition ranks of a list sorted best first: notes with the same bucket share the rank of
/// the first of them. Duplicate keys count once.
fn tied_ranks<K: Eq + Hash>(list: &[(K, i64)]) -> Vec<(&K, usize)> {
    let mut seen = HashSet::with_capacity(list.len());
    let mut out: Vec<(&K, usize)> = Vec::with_capacity(list.len());
    let mut last_bucket = None;
    let mut rank = 0usize;
    for (key, bucket) in list {
        if !seen.insert(key) {
            continue;
        }
        if last_bucket != Some(*bucket) {
            rank = out.len() + 1;
            last_bucket = Some(*bucket);
        }
        out.push((key, rank));
    }
    out
}

/// Fuses a text-match, a vector and a recency list using weighted Reciprocal Rank Fusion
/// (`weight / (k + rank)`, weights `RRF_WEIGHT_*`).
///
/// `lexical` and `vector` are sorted best first and carry a score bucket per note (higher is
/// better): notes in one bucket share a rank, so the lists do not rank what they cannot tell
/// apart. `recency` is sorted best first with plain ranks. A key only in `recency` is not
/// returned: recency orders matches, it does not find them.
///
/// Guarantee: a note in a better bucket of the text list, or of the vector list, outranks one
/// in a worse bucket whatever their recency, because the recency weight is smaller than the
/// weight of one rank step at the deepest rank either list can hold (see the test
/// `recency_weight_is_below_one_rank_step_of_the_deepest_list`). Recency decides only between
/// notes both lists place alike. Another list still counts: a note a worse bucket of the text
/// list but better in the vector list can pass.
///
/// Results are sorted by descending fused score, breaking ties by lexical rank then vector rank.
pub fn rrf_fuse<K>(
    lexical: &[(K, i64)],
    vector: &[(K, i64)],
    recency: &[K],
    k: f64,
) -> Vec<RrfEntry<K>>
where
    K: Eq + Hash + Clone,
{
    let k = if k.is_finite() && k > 0.0 { k } else { RRF_K };
    let mut map: HashMap<K, (f64, Option<usize>, Option<usize>)> = HashMap::new();

    for (key, rank) in tied_ranks(lexical) {
        let entry = map.entry(key.clone()).or_insert((0.0, None, None));
        entry.0 += RRF_WEIGHT_LEXICAL / (k + rank as f64);
        entry.1 = Some(rank);
    }
    for (key, rank) in tied_ranks(vector) {
        let entry = map.entry(key.clone()).or_insert((0.0, None, None));
        entry.0 += RRF_WEIGHT_VECTOR / (k + rank as f64);
        entry.2 = Some(rank);
    }

    let mut seen_rec = HashSet::with_capacity(recency.len());
    let mut rec_rank = 0usize;
    for key in recency {
        if !seen_rec.insert(key) {
            continue;
        }
        rec_rank += 1;
        if let Some(entry) = map.get_mut(key) {
            entry.0 += RRF_WEIGHT_RECENCY / (k + rec_rank as f64);
        }
    }

    let mut fused: Vec<RrfEntry<K>> = map
        .into_iter()
        .map(|(key, (score, lexical_rank, vector_rank))| {
            let match_kind = match (lexical_rank, vector_rank) {
                (Some(_), Some(_)) => MatchKind::Hybrid,
                (Some(_), None) => MatchKind::Lexical,
                (None, Some(_)) => MatchKind::Fuzzy,
                (None, None) => unreachable!("every map entry came from lexical or vector"),
            };
            RrfEntry {
                key,
                score,
                match_kind,
                lexical_rank,
                vector_rank,
            }
        })
        .collect();

    fused.sort_by(|a, b| {
        b.score
            .total_cmp(&a.score)
            .then_with(|| {
                a.lexical_rank
                    .unwrap_or(usize::MAX)
                    .cmp(&b.lexical_rank.unwrap_or(usize::MAX))
            })
            .then_with(|| {
                a.vector_rank
                    .unwrap_or(usize::MAX)
                    .cmp(&b.vector_rank.unwrap_or(usize::MAX))
            })
    });
    fused
}

/// Selects the highest-similarity excerpt from a memory note's body for fuzzy-only matches,
/// bounded to `max_chars` characters.
pub fn best_excerpt(text: &str, query_vec: &[f32], max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let body = proto::memory::parse_frontmatter(text).body;
    let source = if body.trim().is_empty() { text } else { body };

    let mut best_chunk: Option<&str> = None;
    let mut best_sim = f32::NEG_INFINITY;

    for raw_line in source.lines() {
        let line = raw_line.trim();
        if line.is_empty() {
            continue;
        }
        // Split very long single lines into readable character windows so excerpts stay focused.
        let char_indices: Vec<usize> = line.char_indices().map(|(i, _)| i).collect();
        if char_indices.len() <= max_chars.saturating_mul(2) {
            let sim = cosine_similarity(query_vec, &embed_text(line));
            if sim > best_sim {
                best_sim = sim;
                best_chunk = Some(line);
            }
        } else {
            let step = max_chars.max(1);
            let win = max_chars.saturating_mul(2);
            let mut start_ci = 0usize;
            while start_ci < char_indices.len() {
                let start_byte = char_indices[start_ci];
                let end_ci = (start_ci + win).min(char_indices.len());
                let end_byte = if end_ci < char_indices.len() {
                    char_indices[end_ci]
                } else {
                    line.len()
                };
                let slice = line[start_byte..end_byte].trim();
                if !slice.is_empty() {
                    let sim = cosine_similarity(query_vec, &embed_text(slice));
                    if sim > best_sim {
                        best_sim = sim;
                        best_chunk = Some(slice);
                    }
                }
                if end_ci >= char_indices.len() {
                    break;
                }
                start_ci += step;
            }
        }
    }

    let chosen = best_chunk.unwrap_or(source);
    let collapsed = chosen.split_whitespace().collect::<Vec<_>>().join(" ");
    // Secrets go before the cut: one cut in two would not be found afterwards.
    let collapsed = crate::log::redact(&collapsed);
    let mut chars = collapsed.chars();
    let head: String = chars.by_ref().take(max_chars).collect();
    if chars.next().is_some() {
        let cut: String = head.chars().take(max_chars.saturating_sub(1)).collect();
        format!("{cut}…")
    } else {
        head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stopwords_list_is_strictly_sorted() {
        assert!(STOPWORDS.windows(2).all(|w| w[0] < w[1]));
    }

    #[test]
    fn embed_text_is_l2_normalized_and_deterministic() {
        let v1 = embed_text("OAuth2 token refresh with exponential backoff");
        let v2 = embed_text("OAuth2 token refresh with exponential backoff");
        assert_eq!(v1.len(), DIM);
        assert_eq!(v1, v2, "embeddings must be bit-exact deterministic");
        let norm: f32 = v1.iter().map(|x| x * x).sum::<f32>().sqrt();
        assert!((norm - 1.0).abs() < 1e-5, "expected unit norm, got {norm}");

        let empty = embed_text("   ... --- !!! ");
        assert_eq!(empty.len(), DIM);
        assert!(!is_nonzero(&empty));
    }

    fn words(prefix: &str, n: usize) -> String {
        (0..n)
            .map(|i| format!("{prefix}{i}"))
            .collect::<Vec<_>>()
            .join(" ")
    }

    #[test]
    fn a_short_note_is_one_piece_without_front_matter() {
        let text = "---\npinned: true\n---\n# Title\n\nFirst.\n\nSecond.\n";
        assert_eq!(
            chunk_note("a.md", text),
            vec!["# Title\n\nFirst.\n\nSecond.".to_owned()]
        );
        let edge = "x".repeat(CHUNK_CHARS);
        assert_eq!(chunk_note("a.md", &edge), vec![edge.clone()]);
        assert_eq!(chunk_note("a.md", "---\npinned: true\n---\n"), vec!["a"]);
    }

    #[test]
    fn headings_and_blank_lines_cut_paragraphs_that_are_packed_to_the_size() {
        let section = |n: usize| format!("# Section {n}\n{}", words(&format!("s{n}w"), 80));
        let text = (0..6).map(section).collect::<Vec<_>>().join("\n\n");
        let pieces = chunk_note("a.md", &text);
        assert!(pieces.len() >= 3, "{}", pieces.len());
        for piece in &pieces {
            assert!(piece.chars().count() <= CHUNK_CHARS, "{}", piece.len());
        }
        // A heading starts its paragraph even when no blank line comes before it.
        let glued = format!("{}\n# Next\n{}", words("a", 200), words("b", 200));
        let pieces = chunk_note("a.md", &glued);
        assert!(pieces.iter().any(|p| p.contains("# Next\nb0")));
        assert!(pieces[0].ends_with("a199") && !pieces[0].contains("# Next"));
    }

    #[test]
    fn a_long_paragraph_is_cut_at_words_and_pieces_overlap() {
        let text = words("word", 1_000);
        let pieces = chunk_note("a.md", &text);
        assert!(pieces.len() >= 5, "{}", pieces.len());
        let all: HashSet<&str> = text.split(' ').collect();
        for (i, piece) in pieces.iter().enumerate() {
            assert!(piece.chars().count() <= CHUNK_CHARS);
            // No word is split: every word is a word of the note.
            assert!(piece.split_whitespace().all(|w| all.contains(w)), "{i}");
        }
        for pair in pieces.windows(2) {
            let tail = overlap_tail(&pair[0]);
            assert!(tail.chars().count() >= CHUNK_OVERLAP - 12 && pair[1].starts_with(tail));
        }
        let joined = pieces.join(" ");
        assert!(joined.contains("word0") && joined.contains("word999"));
    }

    #[test]
    fn a_word_longer_than_a_piece_is_still_cut() {
        let text = "y".repeat(3_000);
        let pieces = chunk_note("a.md", &text);
        assert!(pieces.len() >= 3);
        assert!(pieces.iter().all(|p| p.chars().count() <= CHUNK_CHARS));
    }

    #[test]
    fn cosine_with_blob_rejects_corrupt_blobs() {
        let orig = embed_text("hybrid memory vector storage");
        let bytes = encode_f32_le(&orig);
        assert_eq!(bytes.len(), DIM * 4);
        assert!((cosine_with_blob(&orig, &bytes).unwrap() - 1.0).abs() < 1e-6);
        assert!(cosine_with_blob(&orig, &[]).is_none());
        assert!(cosine_with_blob(&orig, &bytes[..bytes.len() - 1]).is_none());
        let mut bad = bytes.clone();
        bad[..4].copy_from_slice(&f32::NAN.to_le_bytes());
        assert!(cosine_with_blob(&orig, &bad).is_none());
    }

    #[test]
    fn cosine_similarity_handles_identical_orthogonal_and_invalid_vectors() {
        let v = embed_text("database migration safety");
        assert!((cosine_similarity(&v, &v) - 1.0).abs() < 1e-5);

        let a = vec![1.0, 0.0, 0.0, 0.0];
        let b = vec![0.0, 1.0, 0.0, 0.0];
        assert!(cosine_similarity(&a, &b).abs() < 1e-6);
        assert_eq!(cosine_similarity(&a, &[1.0, 0.0]), 0.0);
        assert_eq!(cosine_similarity(&[], &[]), 0.0);
        assert_eq!(cosine_similarity(&[0.0; 4], &a), 0.0);
    }

    #[test]
    fn vector_recalls_typos_morphology_and_camelcase() {
        let note_auth = embed_note(
            "auth.md",
            "Use exponential backoff when refreshing OAuth2 authentication tokens.",
        );
        let typo_sim = cosine_similarity(&embed_text("authentcation token"), &note_auth);
        assert!(
            typo_sim >= MIN_VECTOR_SIMILARITY,
            "expected typo query similarity >= {MIN_VECTOR_SIMILARITY}, got {typo_sim}"
        );

        let note_camel = embed_note(
            "parser.md",
            "Call parseHTTPResponseHeader and oauth_token_refresh on retry.",
        );
        let camel_sim = cosine_similarity(&embed_text("http response header"), &note_camel);
        assert!(
            camel_sim >= MIN_VECTOR_SIMILARITY,
            "expected camelCase query similarity >= {MIN_VECTOR_SIMILARITY}, got {camel_sim}"
        );
        let snake_sim = cosine_similarity(&embed_text("oauth token refresh"), &note_camel);
        assert!(
            snake_sim >= MIN_VECTOR_SIMILARITY,
            "expected snake_case query similarity >= {MIN_VECTOR_SIMILARITY}, got {snake_sim}"
        );

        let note_morph = embed_note(
            "cache.md",
            "Configure local cache invalidation during deployment.",
        );
        let morph_sim = cosine_similarity(&embed_text("configuring cached deploys"), &note_morph);
        assert!(
            morph_sim >= MIN_VECTOR_SIMILARITY,
            "expected morphological query similarity >= {MIN_VECTOR_SIMILARITY}, got {morph_sim}"
        );

        let unrelated_sim = cosine_similarity(&embed_text("sourdough bread recipe"), &note_auth);
        assert!(
            unrelated_sim < MIN_VECTOR_SIMILARITY,
            "expected unrelated similarity < {MIN_VECTOR_SIMILARITY}, got {unrelated_sim}"
        );
    }

    #[test]
    fn cosine_with_blob_matches_decoded_cosine() {
        let a = embed_text("hybrid memory vector storage");
        let b = embed_text("hybrid memry storage");
        let blob = encode_f32_le(&b);
        let direct = cosine_with_blob(&a, &blob).unwrap();
        assert!((direct - cosine_similarity(&a, &b)).abs() < 1e-6);
        assert_eq!(cosine_with_blob(&a, &blob[..blob.len() - 4]), None);
    }

    fn ranked(keys: &[&'static str]) -> Vec<(&'static str, i64)> {
        keys.iter()
            .enumerate()
            .map(|(i, k)| (*k, -(i as i64)))
            .collect()
    }

    #[test]
    fn rrf_fuse_ranks_hybrid_above_single_signal_and_deduplicates() {
        let lexical = ranked(&["lex_only", "both", "both"]);
        let vector = ranked(&["sem_only", "both", "sem_second"]);
        let fused = rrf_fuse(&lexical, &vector, &[], RRF_K);

        assert_eq!(fused[0].key, "both");
        assert_eq!(fused[0].match_kind, MatchKind::Hybrid);
        assert_eq!(fused[0].lexical_rank, Some(2));
        assert_eq!(fused[0].vector_rank, Some(2));
        let expected_both = (RRF_WEIGHT_LEXICAL + RRF_WEIGHT_VECTOR) / (RRF_K + 2.0);
        assert!((fused[0].score - expected_both).abs() < 1e-12);

        // The text list weighs more than the vector list: its rank-1 item leads the vector's.
        assert_eq!(fused[1].key, "lex_only");
        assert_eq!(fused[1].match_kind, MatchKind::Lexical);
        assert_eq!(fused[2].key, "sem_only");
        assert_eq!(fused[2].match_kind, MatchKind::Fuzzy);
        assert_eq!(fused[3].key, "sem_second");
        assert_eq!(fused[3].match_kind, MatchKind::Fuzzy);
    }

    #[test]
    fn rrf_fuse_recency_orders_only_notes_the_text_ties() {
        // `a` and `b` share a bucket; `c` is in a worse one but is the newest.
        let lexical = vec![("a", 5), ("b", 5), ("c", 4)];
        let recency = ["only_recent", "c", "b", "a"];
        let fused = rrf_fuse(&lexical, &[], &recency, RRF_K);
        let keys: Vec<_> = fused.iter().map(|e| e.key).collect();
        // Recency puts `b` before `a`, but never `c` before either, and adds no note.
        assert_eq!(keys, ["b", "a", "c"]);
        assert_eq!(fused[0].lexical_rank, Some(1));
        assert_eq!(fused[2].lexical_rank, Some(3));
    }

    #[test]
    fn recency_weight_is_below_one_rank_step_of_the_deepest_list() {
        // Longest lists: 2000 text matches, 200 vector matches (`store.rs` caps; `limit` <= 200).
        let step = |weight: f64, depth: f64| {
            weight * (1.0 / (RRF_K + depth) - 1.0 / (RRF_K + depth + 1.0))
        };
        let widest_recency_gap =
            RRF_WEIGHT_RECENCY * (1.0 / (RRF_K + 1.0) - 1.0 / (RRF_K + 2_000.0));
        assert!(widest_recency_gap < step(RRF_WEIGHT_LEXICAL, 2_000.0));
        assert!(widest_recency_gap < step(RRF_WEIGHT_VECTOR, 200.0));
    }

    #[test]
    fn best_excerpt_picks_matching_line_and_strips_frontmatter() {
        let note = "---\npinned: true\n---\nUnrelated morning checklist.\nOAuth2 authentication token refresh runs every hour.\nAnother unrelated footer.";
        let q = embed_text("authentcation token");
        let excerpt = best_excerpt(note, &q, 100);
        assert!(
            excerpt.contains("authentication token"),
            "expected excerpt to pick matching line, got: {excerpt}"
        );
    }
}
