//! Finds where a spoken request starts and ends. The bar sends 20 ms blocks
//! of mono 16-bit audio; this decides which of them belong to a request.
//! Port of the end-of-speech rules in `app/speech.js`.

use std::collections::VecDeque;

/// Samples per second. The bar records at this rate.
pub const RATE: u32 = 16000;
/// One 20 ms block of 16-bit mono audio, in bytes.
pub const BLOCK: usize = (RATE / 25) as usize;
/// Loud blocks in a row before a request starts.
const START: u32 = 4;
/// Blocks kept from before the start, so the first word isn't cut off.
const BEFORE: usize = 14;
/// Quiet blocks that end a request: half a second.
const PAUSE: u32 = 25;
/// The longest request: 30 seconds.
const LONGEST: usize = 1500;

/// What one block means.
#[derive(Debug, PartialEq)]
pub enum Event {
    /// The wrong size. Nothing was kept.
    Invalid,
    /// Not speaking yet.
    Waiting,
    /// Speech began. These blocks, oldest first, end with this one.
    Start(Vec<Vec<u8>>),
    /// Part of the request.
    Speech,
    /// Part of the request, and the last block of it.
    End,
}

/// Louder than background noise.
pub fn is_loud(block: &[u8]) -> bool {
    let samples = block.len() / 2;
    if samples == 0 {
        return false;
    }
    let power: f64 = block
        .chunks_exact(2)
        .map(|s| f64::from(i16::from_le_bytes([s[0], s[1]])).powi(2))
        .sum();
    power > samples as f64 * 380.0 * 380.0
}

/// The block as samples between -1 and 1.
pub fn samples(block: &[u8]) -> Vec<f32> {
    block
        .chunks_exact(2)
        .map(|s| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0)
        .collect()
}

#[derive(Default)]
pub struct Detector {
    before: VecDeque<Vec<u8>>,
    loud: u32,
    quiet: u32,
    blocks: usize,
    active: bool,
}

impl Detector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget any request in progress.
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    pub fn push(&mut self, block: &[u8]) -> Event {
        if block.len() != BLOCK {
            return Event::Invalid;
        }
        let loud = is_loud(block);
        if !self.active {
            self.before.push_back(block.to_vec());
            if self.before.len() > BEFORE {
                self.before.pop_front();
            }
            self.loud = if loud { self.loud + 1 } else { 0 };
            if self.loud < START {
                return Event::Waiting;
            }
            self.active = true;
            self.quiet = 0;
            self.blocks = self.before.len();
            return Event::Start(self.before.drain(..).collect());
        }
        self.blocks += 1;
        self.quiet = if loud { 0 } else { self.quiet + 1 };
        if self.quiet >= PAUSE || self.blocks >= LONGEST {
            self.reset();
            return Event::End;
        }
        Event::Speech
    }
}

/// The words heard, ready to use as a request. Recognizers sometimes return
/// filler for noise; that counts as nothing heard.
pub fn tidy(text: &str) -> String {
    let trimmed = text.trim().trim_end_matches(['.', '!', '?', '。']).trim();
    let lower = trimmed.to_lowercase();
    let filler = ["you", "thank you", "thanks for watching"];
    if filler.contains(&lower.as_str())
        || (trimmed.starts_with('[') && trimmed.ends_with(']'))
        || (trimmed.starts_with('(') && trimmed.ends_with(')'))
        || trimmed.starts_with('♪')
    {
        return String::new();
    }
    trimmed.to_string()
}

/// Setup's try-out asks for "Scroll down" in the language being spoken.
/// Spanish has no local commands, so its phrases are listed here.
pub fn asks_to_scroll_down(text: &str) -> bool {
    const SPANISH: [&str; 4] = [
        "desplázate hacia abajo",
        "desplázate abajo",
        "desplaza hacia abajo",
        "baja la página",
    ];
    let said = tidy(text).to_lowercase();
    SPANISH.contains(&said.as_str())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(level: i16) -> Vec<u8> {
        (0..BLOCK / 2)
            .flat_map(|i| {
                let sample = if i % 2 == 0 { level } else { -level };
                sample.to_le_bytes()
            })
            .collect()
    }

    #[test]
    fn loudness_has_a_threshold() {
        assert!(!is_loud(&block(0)));
        assert!(!is_loud(&block(300)));
        assert!(is_loud(&block(2000)));
        assert!(!is_loud(&[]));
    }

    #[test]
    fn samples_are_scaled() {
        let s = samples(&block(16384));
        assert_eq!(s.len(), BLOCK / 2);
        assert!((s[0] - 0.5).abs() < 1e-6);
        assert!((s[1] + 0.5).abs() < 1e-6);
    }

    #[test]
    fn wrong_sizes_are_ignored() {
        let mut d = Detector::new();
        assert_eq!(d.push(&[0; 10]), Event::Invalid);
        assert_eq!(d.push(&[0; BLOCK + 2]), Event::Invalid);
    }

    #[test]
    fn noise_never_starts_a_request() {
        let mut d = Detector::new();
        for i in 0..200 {
            // Short bursts: three loud blocks, then quiet.
            let level = if i % 5 < 3 { 3000 } else { 0 };
            assert_eq!(d.push(&block(level)), Event::Waiting);
        }
    }

    #[test]
    fn speech_starts_with_the_blocks_before_it() {
        let mut d = Detector::new();
        for _ in 0..20 {
            assert_eq!(d.push(&block(0)), Event::Waiting);
        }
        for _ in 0..3 {
            assert_eq!(d.push(&block(3000)), Event::Waiting);
        }
        match d.push(&block(3000)) {
            Event::Start(blocks) => {
                assert_eq!(blocks.len(), BEFORE);
                assert!(is_loud(blocks.last().unwrap()));
                assert!(!is_loud(&blocks[0]));
            }
            other => panic!("expected a start, got {other:?}"),
        }
    }

    #[test]
    fn a_pause_ends_the_request() {
        let mut d = Detector::new();
        for _ in 0..3 {
            d.push(&block(3000));
        }
        assert!(matches!(d.push(&block(3000)), Event::Start(_)));
        // A short pause mid-sentence doesn't end it.
        for _ in 0..PAUSE - 1 {
            assert_eq!(d.push(&block(0)), Event::Speech);
        }
        assert_eq!(d.push(&block(3000)), Event::Speech);
        for _ in 0..PAUSE - 1 {
            assert_eq!(d.push(&block(0)), Event::Speech);
        }
        assert_eq!(d.push(&block(0)), Event::End);
        // Then it waits for the next one.
        assert_eq!(d.push(&block(0)), Event::Waiting);
    }

    #[test]
    fn long_speech_is_cut_at_thirty_seconds() {
        let mut d = Detector::new();
        let mut ended = None;
        for i in 0..2000 {
            if d.push(&block(3000)) == Event::End {
                ended = Some(i);
                break;
            }
        }
        // Four blocks to start, the rest counted from there.
        assert_eq!(ended, Some(LONGEST - START as usize + 3));
    }

    #[test]
    fn reset_forgets_a_request() {
        let mut d = Detector::new();
        for _ in 0..4 {
            d.push(&block(3000));
        }
        d.reset();
        assert_eq!(d.push(&block(0)), Event::Waiting);
    }

    #[test]
    fn spanish_scroll_phrases_are_known() {
        assert!(asks_to_scroll_down("Desplázate hacia abajo."));
        assert!(asks_to_scroll_down("baja la página"));
        assert!(!asks_to_scroll_down("Abre la calculadora"));
    }

    #[test]
    fn tidy_drops_filler_and_end_punctuation() {
        assert_eq!(tidy("  Open Safari. "), "Open Safari");
        assert_eq!(tidy("Scroll down!"), "Scroll down");
        assert_eq!(tidy("Thank you."), "");
        assert_eq!(tidy("you"), "");
        assert_eq!(tidy("[BLANK_AUDIO]"), "");
        assert_eq!(tidy("(music)"), "");
        assert_eq!(tidy("♪ la la"), "");
        assert_eq!(tidy("What is 2 + 2?"), "What is 2 + 2");
    }
}
