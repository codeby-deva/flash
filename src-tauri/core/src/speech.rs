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
/// Quiet blocks that end a request: two seconds. People stop to think in the
/// middle of a sentence, and half a request does the wrong thing.
const PAUSE: u32 = 100;
/// Loud blocks in a row that count as speaking on. A click or a cough during
/// the pause doesn't start the two seconds again.
const RESUME: u32 = 3;
/// The longest request: 55 seconds. Apple's recognition allows a minute.
const LONGEST: usize = 2750;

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
        self.loud = if loud { self.loud + 1 } else { 0 };
        self.quiet = if self.loud >= RESUME {
            0
        } else {
            self.quiet + 1
        };
        // Someone may be starting again just now.
        if (self.quiet >= PAUSE && !loud) || self.blocks >= LONGEST {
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

/// The words of one request. After a pause Apple's recognition sometimes
/// starts again with only the newest words, so what came before is kept here.
#[derive(Default)]
pub struct Transcript {
    kept: String,
    current: String,
    paused: bool,
}

impl Transcript {
    /// The recognizer's text so far. Returns everything said.
    pub fn hear(&mut self, text: &str) -> String {
        let text = text.trim();
        if !text.is_empty() {
            if self.starts_again(text) {
                self.kept = self.all();
            }
            self.current = text.to_string();
            self.paused = false;
        }
        self.all()
    }

    /// The recognizer closed this part. What follows may start again.
    pub fn pause(&mut self) {
        self.paused = true;
    }

    pub fn all(&self) -> String {
        format!("{} {}", self.kept, self.current).trim().to_string()
    }

    fn starts_again(&self, text: &str) -> bool {
        let words = |t: &str| -> Vec<String> {
            t.split_whitespace()
                .map(|w| {
                    w.trim_matches(|c: char| !c.is_alphanumeric())
                        .to_lowercase()
                })
                .collect()
        };
        let (old, new) = (words(&self.current), words(text));
        if old.is_empty() {
            return false;
        }
        // Recognizers revise words. The same beginning is the same text.
        let same = old.iter().zip(&new).take_while(|(a, b)| a == b).count();
        if same * 2 >= old.len().min(new.len()) {
            return false;
        }
        self.paused || new.len() * 2 < old.len()
    }
}

/// The same sound as one language's recognizer understood it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Reading {
    /// Such as "en" or "es".
    pub language: &'static str,
    pub text: String,
    /// How sure the recognizer was, from 0 to 1. 0 when it didn't say.
    pub sure: f32,
}

const ENGLISH: [&str; 45] = [
    "a", "an", "and", "are", "app", "can", "click", "close", "do", "find", "for", "from", "go",
    "how", "i", "in", "is", "it", "me", "my", "new", "of", "on", "open", "play", "please", "press",
    "scroll", "search", "send", "show", "that", "the", "then", "this", "to", "type", "up", "down",
    "want", "what", "with", "write", "you", "your",
];
const SPANISH: [&str; 50] = [
    "a",
    "abre",
    "abrir",
    "al",
    "aquí",
    "baja",
    "busca",
    "cierra",
    "clic",
    "como",
    "cómo",
    "con",
    "cuál",
    "de",
    "del",
    "el",
    "en",
    "envía",
    "es",
    "escribe",
    "esta",
    "este",
    "favor",
    "haz",
    "la",
    "las",
    "lo",
    "los",
    "me",
    "mi",
    "mis",
    "muéstrame",
    "para",
    "pon",
    "por",
    "puedes",
    "pulsa",
    "que",
    "qué",
    "quiero",
    "se",
    "sube",
    "tu",
    "un",
    "una",
    "ve",
    "y",
    "ya",
    "dile",
    "manda",
];

impl Reading {
    /// The share of everyday words. The wrong language has few of them.
    fn everyday(&self) -> f32 {
        let list: &[&str] = if self.language == "es" {
            &SPANISH
        } else {
            &ENGLISH
        };
        let words: Vec<String> = self
            .text
            .split_whitespace()
            .map(|w| {
                w.trim_matches(|c: char| !c.is_alphanumeric())
                    .to_lowercase()
            })
            .collect();
        let known = words.iter().filter(|w| list.contains(&w.as_str())).count();
        known as f32 / words.len().max(1) as f32
    }

    fn score(&self) -> f32 {
        if self.text.trim().is_empty() {
            return -1.0;
        }
        let sure = if self.sure > 0.0 { self.sure } else { 0.5 };
        sure + self.everyday() * 0.5
    }

    /// So clearly right that the other language needn't be tried.
    pub fn clear(&self) -> bool {
        self.sure >= 0.85 && self.everyday() >= 0.3
    }

    /// The likelier of two. The first one stays when they are equally likely.
    pub fn or(self, other: Reading) -> Reading {
        if other.score() > self.score() {
            other
        } else {
            self
        }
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
        for _ in 0..RESUME {
            assert_eq!(d.push(&block(3000)), Event::Speech);
        }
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
    fn a_pause_to_think_is_part_of_the_request() {
        let mut d = Detector::new();
        hear(&mut d, &[(0, 50)]);
        // 1.6 seconds of thinking, twice.
        let parts = [(3000, 40), (0, 80), (3000, 40), (0, 80), (3000, 40)];
        assert_eq!(hear(&mut d, &parts), []);
        // Done. A click in the silence doesn't make it wait longer.
        assert_eq!(hear(&mut d, &[(0, 60), (3000, 1), (0, 39)]), [Event::End]);
    }

    #[test]
    fn long_speech_is_cut_in_time() {
        let mut d = Detector::new();
        let mut ended = None;
        for i in 0..3000 {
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
    fn words_before_a_pause_are_kept() {
        let mut t = Transcript::default();
        t.hear("open");
        assert_eq!(t.hear("Open YouTube and"), "Open YouTube and");
        // It starts again without saying so.
        assert_eq!(t.hear("play"), "Open YouTube and play");
        assert_eq!(
            t.hear("play some music"),
            "Open YouTube and play some music"
        );
        // It says that a part is closed, then starts again.
        t.pause();
        assert_eq!(
            t.hear("that I like very much"),
            "Open YouTube and play some music that I like very much"
        );
        // Nothing new at the end takes nothing away.
        assert_eq!(
            t.hear(""),
            "Open YouTube and play some music that I like very much"
        );
    }

    #[test]
    fn revised_words_are_not_repeated() {
        let mut t = Transcript::default();
        t.hear("or");
        assert_eq!(t.hear("open"), "open");
        assert_eq!(t.hear("open the new tube"), "open the new tube");
        t.pause();
        // The whole text again, only tidied.
        assert_eq!(t.hear("Open the YouTube."), "Open the YouTube.");
    }

    #[test]
    fn the_language_that_was_spoken_wins() {
        let read = |language, text: &str, sure| Reading {
            language,
            text: text.into(),
            sure,
        };
        for (en, es, spoken) in [
            (("Aubrey cursor", 0.45), ("abre Cursor", 0.9), "es"),
            (
                ("open the last email", 0.8),
                ("o pende las timel", 0.3),
                "en",
            ),
            // Neither recognizer says how sure it is.
            (("Boosca la photo", 0.0), ("busca la foto", 0.0), "es"),
            (("open Cursor", 0.0), ("open cursor", 0.0), "en"),
            // One of them heard nothing.
            (("", 0.0), ("baja", 0.4), "es"),
            (("scroll down", 0.3), ("", 0.9), "en"),
        ] {
            let (en, es) = (read("en", en.0, en.1), read("es", es.0, es.1));
            assert_eq!(en.clone().or(es.clone()).language, spoken, "{en:?} {es:?}");
            assert_eq!(es.or(en).language, spoken);
        }
    }

    #[test]
    fn only_a_clear_reading_skips_the_other_language() {
        let read = |text: &str, sure| Reading {
            language: "en",
            text: text.into(),
            sure,
        };
        assert!(read("open the mail", 0.95).clear());
        assert!(!read("open the mail", 0.6).clear());
        assert!(!read("open the mail", 0.0).clear());
        // Sure of itself, but these aren't words people use.
        assert!(!read("Aubrey cursor", 0.95).clear());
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
