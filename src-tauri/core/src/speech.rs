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
    /// What began was only the noise of the room. Forget it.
    Noise,
}

/// Sound above this level (RMS) counts as speech in a silent room.
const LOUD: f64 = 380.0;
/// Blocks that show how loud the room is: the last two seconds.
const ROOM: usize = 100;
/// Blocks to hear before that says anything.
const KNOWN: usize = 25;

/// The average strength (RMS) of a block.
fn strength(block: &[u8]) -> f64 {
    let samples = block.len() / 2;
    if samples == 0 {
        return 0.0;
    }
    let power: f64 = block
        .chunks_exact(2)
        .map(|s| f64::from(i16::from_le_bytes([s[0], s[1]])).powi(2))
        .sum();
    (power / samples as f64).sqrt()
}

/// Louder than background noise in a quiet room.
pub fn is_loud(block: &[u8]) -> bool {
    strength(block) > LOUD
}

/// The block as samples between -1 and 1.
pub fn samples(block: &[u8]) -> Vec<f32> {
    block
        .chunks_exact(2)
        .map(|s| f32::from(i16::from_le_bytes([s[0], s[1]])) / 32768.0)
        .collect()
}

/// How loud a block is, from 0 to 1, for the wave in the bar. Speech sits
/// between about -50 and -15 dB. Same scale as `loudness` in `app/wave.js`.
pub fn level(block: &[u8]) -> f64 {
    let samples = block.len() / 2;
    if samples == 0 {
        return 0.0;
    }
    let power: f64 = block
        .chunks_exact(2)
        .map(|s| f64::from(i16::from_le_bytes([s[0], s[1]])).powi(2))
        .sum();
    let db = 10.0 * (power / samples as f64 / 2f64.powi(30) + 1e-9).log10();
    ((db + 52.0) / 36.0).clamp(0.0, 1.0)
}

/// Turns the microphone's own rate (often 44.1 or 48 kHz) into 16 kHz
/// blocks. Lower rates are stretched to fit.
pub struct Resampler {
    /// Input samples per output sample.
    ratio: f64,
    position: f64,
    sum: f32,
    count: u32,
    last: f32,
    block: Vec<u8>,
}

impl Resampler {
    /// None for a rate that can't be real.
    pub fn new(rate: f64) -> Option<Self> {
        if !(1000.0..=768_000.0).contains(&rate) {
            return None;
        }
        Some(Resampler {
            ratio: rate / f64::from(RATE),
            position: 0.0,
            sum: 0.0,
            count: 0,
            last: 0.0,
            block: Vec::with_capacity(BLOCK),
        })
    }

    /// Adds samples between -1 and 1 and returns every block now complete.
    pub fn push(&mut self, input: &[f32]) -> Vec<Vec<u8>> {
        let mut blocks = Vec::new();
        for &sample in input {
            let sample = if sample.is_finite() { sample } else { 0.0 };
            self.sum += sample;
            self.count += 1;
            self.position += 1.0;
            while self.position >= self.ratio {
                self.position -= self.ratio;
                if self.count > 0 {
                    self.last = self.sum / self.count as f32;
                    self.sum = 0.0;
                    self.count = 0;
                }
                let value = (self.last.clamp(-1.0, 1.0) * 32767.0) as i16;
                self.block.extend_from_slice(&value.to_le_bytes());
                if self.block.len() == BLOCK {
                    blocks.push(std::mem::replace(
                        &mut self.block,
                        Vec::with_capacity(BLOCK),
                    ));
                }
            }
        }
        blocks
    }
}

#[derive(Default)]
pub struct Detector {
    before: VecDeque<Vec<u8>>,
    loud: u32,
    quiet: u32,
    blocks: usize,
    active: bool,
    /// How loud each block of this request was.
    levels: Vec<f64>,
    /// How loud the last two seconds were, speaking or not.
    room: VecDeque<f64>,
}

impl Detector {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget any request in progress. The room stays as loud as it was.
    pub fn reset(&mut self) {
        *self = Self {
            room: std::mem::take(&mut self.room),
            ..Self::default()
        };
    }

    /// Speech has gaps, so the quietest moment of the last two seconds is the
    /// room itself, such as a fan. Speech has to be clearly louder. The limit
    /// keeps one long, loud sound from passing for the room.
    fn threshold(&self) -> f64 {
        if self.room.len() < KNOWN {
            return LOUD;
        }
        let floor = self.room.iter().copied().fold(f64::INFINITY, f64::min);
        (floor * 2.0).clamp(LOUD, 2000.0)
    }

    pub fn push(&mut self, block: &[u8]) -> Event {
        if block.len() != BLOCK {
            return Event::Invalid;
        }
        let strength = strength(block);
        self.room.push_back(strength);
        if self.room.len() > ROOM {
            self.room.pop_front();
        }
        let threshold = self.threshold();
        let loud = strength > threshold;
        self.levels.push(strength);
        if !self.active {
            if self.levels.len() > BEFORE {
                self.levels.remove(0);
            }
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
            // Noise can start a request before the room's own level is known.
            let spoken = self.levels.iter().filter(|l| **l > threshold).count();
            self.reset();
            return if spoken < START as usize {
                Event::Noise
            } else {
                Event::End
            };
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
    fn level_matches_the_wave_scale() {
        assert_eq!(level(&block(0)), 0.0);
        assert_eq!(level(&[]), 0.0);
        assert!(level(&block(3000)) > 0.5);
        assert_eq!(level(&block(32767)), 1.0);
    }

    #[test]
    fn resampling_keeps_twenty_millisecond_blocks() {
        // One second of a 440 Hz tone at 48 kHz, sent in uneven pieces.
        let tone: Vec<f32> = (0..48000)
            .map(|i| (i as f32 * 440.0 * std::f32::consts::TAU / 48000.0).sin() * 0.5)
            .collect();
        let mut r = Resampler::new(48000.0).unwrap();
        let mut blocks = Vec::new();
        for piece in tone.chunks(1023) {
            blocks.extend(r.push(piece));
        }
        assert_eq!(blocks.len(), 50);
        assert!(blocks.iter().all(|b| b.len() == BLOCK));
        assert!(blocks.iter().all(|b| is_loud(b)));
    }

    #[test]
    fn resampling_handles_odd_and_low_rates() {
        let mut r = Resampler::new(44100.0).unwrap();
        let blocks = r.push(&vec![0.25; 44100]);
        assert!((49..=50).contains(&blocks.len()));
        let mut r = Resampler::new(8000.0).unwrap();
        assert_eq!(r.push(&vec![0.25; 8000]).len(), 50);
        assert!(Resampler::new(0.0).is_none());
        assert!(Resampler::new(f64::NAN).is_none());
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

    /// Ends of requests in a run of blocks: (level, how many).
    fn hear(d: &mut Detector, parts: &[(i16, usize)]) -> Vec<Event> {
        let mut events = Vec::new();
        for (level, count) in parts {
            for _ in 0..*count {
                let event = d.push(&block(*level));
                if matches!(event, Event::End | Event::Noise) {
                    events.push(event);
                }
            }
        }
        events
    }

    #[test]
    fn a_request_ends_with_a_fan_running() {
        let mut d = Detector::new();
        hear(&mut d, &[(600, 60)]);
        let pause = PAUSE as usize;
        assert_eq!(hear(&mut d, &[(4000, 40), (600, pause)]), [Event::End]);
        assert_eq!(hear(&mut d, &[(4000, 40), (600, pause)]), [Event::End]);
    }

    #[test]
    fn a_noisy_room_alone_is_never_a_request() {
        let mut d = Detector::new();
        assert!(!hear(&mut d, &[(600, 2000)]).contains(&Event::End));
    }

    #[test]
    fn a_quiet_voice_over_a_little_noise_is_heard() {
        let mut d = Detector::new();
        let parts = [(300, 60), (800, 20), (300, PAUSE as usize)];
        assert_eq!(hear(&mut d, &parts), [Event::End]);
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
