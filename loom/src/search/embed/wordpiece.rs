//! bge-small's tokenizer: BERT's uncased basic split (clean, CJK, punctuation, lower case, accents off) and
//! WordPiece over its `vocab.txt`, so no tokenizer library or `tokenizer.json` is needed.

use std::collections::HashMap;

use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::error::{Error, Result};

const MAX_WORD_CHARS: usize = 100;

pub struct WordPiece {
    vocab: HashMap<String, i64>,
    unk: i64,
    cls: i64,
    sep: i64,
}

/// BERT's rule: every ASCII symbol, and Unicode punctuation (category P*) in the blocks loom's text uses.
fn punctuation(c: char) -> bool {
    c.is_ascii_punctuation()
        || matches!(c as u32,
            0xA1 | 0xA7 | 0xAB | 0xB6 | 0xB7 | 0xBB | 0xBF | 0x2010..=0x2027 | 0x2030..=0x2043 | 0x2045..=0x2051
            | 0x2053..=0x205E | 0x2E00..=0x2E7F | 0x3001..=0x3003 | 0x3008..=0x3011 | 0x3014..=0x301F
            | 0xFF01..=0xFF03 | 0xFF05..=0xFF0A | 0xFF0C..=0xFF0F)
}

/// Dropped like BERT's control characters: Cc and the format characters (zero-width, bidi marks, BOM).
fn dropped(c: char) -> bool {
    (c.is_control() && !matches!(c, '\t' | '\n' | '\r'))
        || matches!(c as u32, 0x00AD | 0x200B..=0x200F | 0x202A..=0x202E | 0x2060..=0x206F | 0xFEFF)
}

fn cjk(c: char) -> bool {
    matches!(c as u32,
        0x4E00..=0x9FFF | 0x3400..=0x4DBF | 0x20000..=0x2A6DF | 0x2A700..=0x2B73F | 0x2B740..=0x2B81F
        | 0x2B820..=0x2CEAF | 0xF900..=0xFAFF | 0x2F800..=0x2FA1F)
}

impl WordPiece {
    pub fn new(vocab_txt: &str) -> Result<WordPiece> {
        let vocab: HashMap<String, i64> =
            vocab_txt.lines().enumerate().map(|(i, l)| (l.to_string(), i as i64)).collect();
        let id = |t: &str| vocab.get(t).copied().ok_or_else(|| Error::internal(format!("vocab.txt has no {t}")));
        Ok(WordPiece { unk: id("[UNK]")?, cls: id("[CLS]")?, sep: id("[SEP]")?, vocab })
    }

    fn words(text: &str) -> Vec<String> {
        let mut words = Vec::new();
        let mut cur = String::new();
        for c in text.chars() {
            if c == '\0' || c == '\u{FFFD}' || dropped(c) {
                continue;
            }
            if c.is_whitespace() || cjk(c) || punctuation(c) {
                if !cur.is_empty() {
                    words.push(std::mem::take(&mut cur));
                }
                if !c.is_whitespace() {
                    words.push(c.to_string());
                }
                continue;
            }
            cur.push(c);
        }
        if !cur.is_empty() {
            words.push(cur);
        }
        words
    }

    /// `[CLS] pieces [SEP]`, at most `max` ids.
    pub fn encode(&self, text: &str, max: usize) -> Vec<i64> {
        let mut ids = vec![self.cls];
        for w in Self::words(text) {
            if ids.len() >= max - 1 {
                break;
            }
            let w: String = w.to_lowercase().nfd().filter(|c| !is_combining_mark(*c)).collect();
            let chars: Vec<char> = w.chars().collect();
            if chars.is_empty() {
                continue;
            }
            if chars.len() > MAX_WORD_CHARS {
                ids.push(self.unk);
                continue;
            }
            let mut pieces = Vec::new();
            let mut start = 0;
            while start < chars.len() {
                let mut end = chars.len();
                let mut found = None;
                while start < end {
                    let piece: String = chars[start..end].iter().collect();
                    let piece = if start > 0 { format!("##{piece}") } else { piece };
                    if let Some(&id) = self.vocab.get(&piece) {
                        found = Some(id);
                        break;
                    }
                    end -= 1;
                }
                match found {
                    Some(id) => {
                        pieces.push(id);
                        start = end;
                    }
                    None => {
                        pieces = vec![self.unk];
                        break;
                    }
                }
            }
            ids.extend(pieces);
        }
        ids.truncate(max - 1);
        ids.push(self.sep);
        ids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VOCAB: &str = "[PAD]\n[UNK]\n[CLS]\n[SEP]\nthe\nowner\nt\n##ld\n##s\n,\n.\ncafe\nrun\n##ning\n你\n";

    #[test]
    fn splits_like_bert_uncased() {
        let wp = WordPiece::new(VOCAB).unwrap();
        assert_eq!(wp.encode("The owner, TLDs.", 512), vec![2, 4, 5, 9, 6, 7, 8, 10, 3]);
        assert_eq!(wp.encode("Café running 你", 512), vec![2, 11, 12, 13, 14, 3], "accents off, CJK split");
        assert_eq!(wp.encode("zebra owner", 512), vec![2, 1, 5, 3], "an unknown word is one [UNK]");
    }

    #[test]
    fn stops_at_the_limit_with_sep_last() {
        let wp = WordPiece::new(VOCAB).unwrap();
        let ids = wp.encode(&"the ".repeat(100), 8);
        assert_eq!(ids.len(), 8);
        assert_eq!((ids[0], ids[7]), (2, 3));
    }
}
