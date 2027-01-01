//! Offline BPE counting for the optimizer. Vocabularies are shared with
//! vela.tools.token_count and pinned by digest; no model data in the binary.
use base64::{engine::general_purpose::STANDARD, Engine};
use fancy_regex::Regex;
use serde_json::Value;
use std::{
    cmp::Reverse,
    collections::{BinaryHeap, HashMap},
    fs,
    path::PathBuf,
};
use unicode_normalization::UnicodeNormalization;
use vela_core::{Error, Result};

const O200K: &str = r"[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]*[\p{Ll}\p{Lm}\p{Lo}\p{M}]+(?i:'s|'t|'re|'ve|'m|'ll|'d)?|[^\r\n\p{L}\p{N}]?[\p{Lu}\p{Lt}\p{Lm}\p{Lo}\p{M}]+[\p{Ll}\p{Lm}\p{Lo}\p{M}]*(?i:'s|'t|'re|'ve|'m|'ll|'d)?|\p{N}{1,3}| ?[^\s\p{L}\p{N}]+[\r\n/]*|\s*[\r\n]+|\s+(?!\S)|\s+";
const CL100K: &str = r"'(?i:[sdmt]|ll|ve|re)|[^\r\n\p{L}\p{N}]?+\p{L}++|\p{N}{1,3}+| ?[^\s\p{L}\p{N}]++[\r\n]*+|\s++$|\s*[\r\n]|\s+(?!\S)|\s";

fn unsupported(msg: impl ToString) -> Error {
    Error::new(0, "E_UNSUPPORTED", msg.to_string())
}

pub struct Counter {
    // rank and mandatory split offset (zero for tiktoken)
    merges: HashMap<Vec<u8>, (usize, usize)>,
    cache: HashMap<String, usize>,
    splits: Vec<Regex>,
    specials: Option<Regex>,
    normalize: bool,
}

impl Counter {
    pub fn open(name: &str) -> Result<Self> {
        let (path, sha, split) = match name {
            "o200k_base" => (
                "fb374d419588a4632f3f557e76b4b70aebbca790",
                "446a9538cb6c348e3516120d7c08b09f57c36495e2acfffe59a5bf8b0cfb1a2d",
                Some(O200K),
            ),
            "cl100k_base" => (
                "9b5ad71b2ce5302211f9c61530b329a4922fc6a4",
                "223921b76ee99bde995b7ff738513eef100fb51d18c93597a113bcffe865b2a7",
                Some(CL100K),
            ),
            "Qwen3" => (
                "Qwen3.json",
                "aeb13307a71acd8fe81861d94ad54ab689df773318809eed3cbe794b4492dae4",
                None,
            ),
            "DeepSeek-V3" => (
                "DeepSeek-V3.json",
                "621ac2e32d0dba658404412318818aaa8ce8cda492e59830109d8da6b517fb41",
                None,
            ),
            _ => return Err(unsupported(format!("Unknown tokenizer {name}"))),
        };
        let root = std::env::var_os("VELA_TOKENIZERS")
            .map(PathBuf::from)
            .unwrap_or_else(|| ".cache/vela-tokenizers".into());
        let data = fs::read(root.join(path))
            .ok()
            .filter(|data| crate::hash(data) == sha)
            .ok_or_else(|| {
                unsupported(format!(
                    "No verified tokenizer data for {name}. Run python -m vela.tools.token_count"
                ))
            })?;
        let mut counter = Self {
            merges: HashMap::new(),
            cache: HashMap::new(),
            splits: vec![],
            specials: None,
            normalize: false,
        };
        if let Some(pattern) = split {
            counter
                .splits
                .push(Regex::new(pattern).map_err(unsupported)?);
            for (rank, line) in data.split(|&x| x == b'\n').enumerate() {
                if let Some(end) = line.iter().position(|&x| x == b' ') {
                    let key = STANDARD.decode(&line[..end]).map_err(unsupported)?;
                    counter.merges.insert(key, (rank, 0));
                }
            }
        } else {
            counter.load_json(serde_json::from_slice(&data).map_err(unsupported)?)?;
        }
        Ok(counter)
    }

    // Both pinned JSON models use the GPT-2 reversible byte alphabet.
    fn load_json(&mut self, data: Value) -> Result<()> {
        self.normalize = data["normalizer"]["type"] == "NFC";
        let mut names: Vec<_> = data["added_tokens"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|t| t["content"].as_str())
            .collect();
        names.sort_by_key(|s| Reverse(s.len()));
        self.specials = Some(
            Regex::new(
                &names
                    .into_iter()
                    .map(fancy_regex::escape)
                    .collect::<Vec<_>>()
                    .join("|"),
            )
            .map_err(unsupported)?,
        );
        for split in data["pre_tokenizer"]["pretokenizers"].as_array().unwrap() {
            if let Some(pattern) = split["pattern"]["Regex"].as_str() {
                self.splits.push(Regex::new(pattern).map_err(unsupported)?);
            }
        }
        let mut alphabet = [0u8; 512];
        let mut next = 256;
        for b in 0..=255u8 {
            let cp = if matches!(b,33..=126|161..=172|174..=255) {
                b as usize
            } else {
                next += 1;
                next - 1
            };
            alphabet[cp] = b;
        }
        for (rank, m) in data["model"]["merges"]
            .as_array()
            .unwrap()
            .iter()
            .enumerate()
        {
            let (a, b) = if let Some(s) = m.as_str() {
                s.split_once(' ').unwrap()
            } else {
                (m[0].as_str().unwrap(), m[1].as_str().unwrap())
            };
            let bytes = a
                .chars()
                .chain(b.chars())
                .map(|c| alphabet[c as usize])
                .collect();
            self.merges.insert(bytes, (rank, a.chars().count()));
        }
        Ok(())
    }
    pub fn count(&mut self, text: &str) -> Result<usize> {
        let mut pos = 0;
        let mut count = 0;
        if let Some(special) = self.specials.clone() {
            for token in special.find_iter(text) {
                let t = token.map_err(unsupported)?;
                count += 1 + self.ordinary(&text[pos..t.start()])?;
                pos = t.end();
            }
        }
        count += self.ordinary(&text[pos..])?;
        Ok(count)
    }
    fn ordinary(&mut self, text: &str) -> Result<usize> {
        let normalized;
        let text = if self.normalize {
            normalized = text.nfc().collect::<String>();
            &normalized
        } else {
            text
        };
        let mut parts = vec![text];
        for regex in &self.splits {
            let mut next = Vec::new();
            for part in parts {
                let mut i = 0;
                for item in regex.find_iter(part) {
                    let t = item.map_err(unsupported)?;
                    if t.start() > i {
                        next.push(&part[i..t.start()]);
                    }
                    next.push(t.as_str());
                    i = t.end();
                }
                if i < part.len() {
                    next.push(&part[i..]);
                }
            }
            parts = next;
        }
        let mut total = 0;
        for piece in parts {
            if let Some(n) = self.cache.get(piece) {
                total += n;
                continue;
            }
            let n = self.merged_len(piece.as_bytes());
            if piece.len() <= 1024 {
                self.cache.insert(piece.into(), n);
            }
            total += n;
        }
        Ok(total)
    }
    fn merged_len(&self, bytes: &[u8]) -> usize {
        let n = bytes.len();
        if n <= 1 {
            return n;
        }
        // Each run is a linked list of byte spans. Keep a priority queue of
        // adjacent merge candidates; discard entries invalidated by a merge.
        let mut prev: Vec<_> = (0..=n).map(|i| i.saturating_sub(1)).collect();
        let mut next: Vec<_> = (1..=n + 1).collect();
        let mut queue = BinaryHeap::new();
        let schedule = |i: usize, next: &[usize], queue: &mut BinaryHeap<_>| {
            let j = next[i];
            if j < n {
                let k = next[j];
                if let Some(&(rank, split)) = self.merges.get(&bytes[i..k]) {
                    if split == 0 || split == j - i {
                        queue.push(Reverse((rank, i, j, k)));
                    }
                }
            }
        };
        for i in 0..n - 1 {
            schedule(i, &next, &mut queue);
        }
        let mut length = n;
        while let Some(Reverse((_, i, j, k))) = queue.pop() {
            if next[i] != j || next[j] != k {
                continue;
            }
            length -= 1;
            prev[k] = i;
            next[i] = k;
            next[j] = n + 1;
            if i != 0 {
                schedule(prev[i], &next, &mut queue);
            }
            schedule(i, &next, &mut queue);
        }
        length
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verified_optional_vocabularies() {
        if std::env::var_os("VELA_TOKENIZERS").is_none() {
            return;
        }
        let sample = "vela! 0.6;\nsvg! \"0 0 400 400\"{text! {|西湖亭 Café — Café  👨‍👧|}}";
        let fixture =
            include_str!("../../../tests/fixtures/08-pelican-import.vela").replace("\r\n", "\n");
        for (name, a, b) in [
            ("o200k_base", 34, 10417),
            ("cl100k_base", 39, 10462),
            ("Qwen3", 37, 14652),
            ("DeepSeek-V3", 35, 10609),
        ] {
            let mut counter = Counter::open(name).unwrap();
            assert_eq!(counter.count(sample).unwrap(), a, "{name}");
            assert_eq!(counter.count(&fixture).unwrap(), b, "{name}");
        }
    }
}
