//! The Mac's own speech recognition. Audio is recognized on this Mac. Only
//! when the person chose Apple's online recognition, and the Mac has no
//! model for the language, does the sound go to Apple.
//!
//! Problems are reported as short codes that the pages explain: no-language,
//! no-model, unavailable, no-input and engine.

use std::ptr::NonNull;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use block2::RcBlock;
use flash_core::speech::{level, samples, Detector, Event, Reading, Resampler, Transcript, RATE};
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::AllocAnyThread;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_avf_audio::{
    AVAudioEngine, AVAudioFormat, AVAudioPCMBuffer, AVAudioTime, AVSpeechBoundary,
    AVSpeechSynthesisVoice, AVSpeechSynthesizer, AVSpeechUtterance,
};
use objc2_foundation::{NSArray, NSError, NSLocale, NSOperationQueue, NSString};
use objc2_speech::{
    SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognitionTask,
    SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus,
};

use super::{Command, Heard, Permission};

thread_local! {
    /// Lives on the main thread.
    static SPEAKER: std::cell::OnceCell<Retained<AVSpeechSynthesizer>> =
        const { std::cell::OnceCell::new() };
}
/// When Flash's own voice is expected to have finished.
static TALKING: Mutex<Option<std::time::Instant>> = Mutex::new(None);

pub fn say(app: &tauri::AppHandle, text: String, locale: Option<String>) {
    if text.is_empty() {
        return;
    }
    let letters = text.chars().count() as u64;
    *TALKING.lock().unwrap() =
        Some(std::time::Instant::now() + Duration::from_millis(1200 + letters * 75));
    let _ = app.run_on_main_thread(move || {
        SPEAKER.with(|speaker| unsafe {
            let speaker = speaker.get_or_init(|| AVSpeechSynthesizer::new());
            speaker.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate);
            let words = AVSpeechUtterance::speechUtteranceWithString(&NSString::from_str(&text));
            let voice = locale.and_then(|l| {
                AVSpeechSynthesisVoice::voiceWithLanguage(Some(&NSString::from_str(&l)))
            });
            words.setVoice(voice.as_deref());
            speaker.speakUtterance(&words);
        });
    });
}

pub fn hush(app: &tauri::AppHandle) {
    if TALKING.lock().unwrap().take().is_none() {
        return;
    }
    let _ = app.run_on_main_thread(|| {
        SPEAKER.with(|speaker| {
            if let Some(speaker) = speaker.get() {
                unsafe { speaker.stopSpeakingAtBoundary(AVSpeechBoundary::Immediate) };
            }
        });
    });
}

pub fn speaking() -> bool {
    TALKING
        .lock()
        .unwrap()
        .is_some_and(|until| std::time::Instant::now() < until)
}

/// No sound at all for this long means the microphone stopped.
const SILENT: Duration = Duration::from_secs(3);

/// Apple's code for "No speech detected".
const NO_SPEECH: isize = 1110;

pub fn mic() -> Permission {
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return Permission::Restricted;
    };
    match unsafe { AVCaptureDevice::authorizationStatusForMediaType(audio) } {
        AVAuthorizationStatus::Authorized => Permission::Ready,
        AVAuthorizationStatus::NotDetermined => Permission::Ask,
        AVAuthorizationStatus::Denied => Permission::Off,
        _ => Permission::Restricted,
    }
}

pub fn speech() -> Permission {
    match unsafe { SFSpeechRecognizer::authorizationStatus() } {
        SFSpeechRecognizerAuthorizationStatus::Authorized => Permission::Ready,
        SFSpeechRecognizerAuthorizationStatus::NotDetermined => Permission::Ask,
        SFSpeechRecognizerAuthorizationStatus::Denied => Permission::Off,
        _ => Permission::Restricted,
    }
}

/// A one-time answer from a block that macOS may call on any thread.
fn answer<T: Send + 'static>() -> (
    impl Fn(T) + Send + Sync + 'static,
    tokio::sync::oneshot::Receiver<T>,
) {
    let (tx, rx) = tokio::sync::oneshot::channel();
    let tx = Mutex::new(Some(tx));
    (
        move |value| {
            if let Some(tx) = tx.lock().unwrap().take() {
                let _ = tx.send(value);
            }
        },
        rx,
    )
}

/// Shows the macOS question about the microphone, once.
pub async fn ask_mic() -> bool {
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return false;
    };
    let rx = {
        let (reply, rx) = answer();
        let block = RcBlock::new(move |granted: Bool| reply(granted.as_bool()));
        unsafe { AVCaptureDevice::requestAccessForMediaType_completionHandler(audio, &block) };
        rx
    };
    rx.await.unwrap_or(false)
}

/// Shows the macOS question about speech recognition, once.
pub async fn ask_speech() -> bool {
    let rx = {
        let (reply, rx) = answer();
        let block = RcBlock::new(move |status: SFSpeechRecognizerAuthorizationStatus| {
            reply(status == SFSpeechRecognizerAuthorizationStatus::Authorized)
        });
        unsafe { SFSpeechRecognizer::requestAuthorization(&block) };
        rx
    };
    rx.await.unwrap_or(false)
}

/// A recognizer for one language.
struct Ear {
    recognizer: Retained<SFSpeechRecognizer>,
    /// Such as "en".
    language: &'static str,
    on_device: bool,
}

/// What every utterance needs.
struct Shared {
    format: Retained<AVAudioFormat>,
    hints: Retained<NSArray<NSString>>,
    apps: Arc<Vec<String>>,
    heard: Arc<dyn Fn(Heard) + Send + Sync>,
    /// Back to the thread that listens.
    tell: Sender<Command>,
}

/// One spoken request on its way to text.
struct Utterance {
    id: u64,
    language: &'static str,
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
    task: Retained<SFSpeechRecognitionTask>,
    /// Set once it has reported, or when it is no longer wanted.
    done: Arc<AtomicBool>,
    said: Arc<Mutex<Said>>,
    /// The sound, for a second language. In memory, until the request is read.
    audio: Vec<Vec<u8>>,
}

/// What was said so far, shared with the recognizer's own thread.
#[derive(Default)]
struct Said {
    words: Transcript,
    /// How sure the recognizer was of each word, added up, and of how many.
    sure: (f32, u32),
    /// The person finished, so the next final text is the request.
    ended: bool,
    /// The recognizer finished before the person did.
    early: bool,
}

impl Utterance {
    fn cancel(&self) {
        self.done.store(true, Ordering::SeqCst);
        unsafe { self.task.cancel() };
    }

    fn reading(&self) -> Reading {
        let said = self.said.lock().unwrap();
        Reading {
            language: self.language,
            text: said.words.all(),
            sure: said.sure.0 / said.sure.1.max(1) as f32,
        }
    }
}

/// The other language's turn at a request that is over.
struct Second {
    first: Reading,
    utterance: Utterance,
    since: Instant,
}

/// The second language gets this long. Then the first one's words count.
const PATIENCE: Duration = Duration::from_secs(4);

/// Starts listening to the microphone in its own thread. A locale is a
/// language such as "en-US"; None follows the Mac's own language settings. With
/// two, the first one listens and the second one hears the same sound when the
/// first isn't sure. `name` is what Flash answers to, and `apps` are the names
/// of the apps on this Mac. Recording happens here, not in a web page, so it keeps going
/// while the bar is hidden.
pub fn listen(
    locales: Vec<Option<String>>,
    online: bool,
    name: Option<String>,
    apps: Arc<Vec<String>>,
    heard: Arc<dyn Fn(Heard) + Send + Sync>,
) -> Result<Sender<Command>, String> {
    let (tx, rx) = channel();
    let (ready_tx, ready_rx) = channel();
    let tap = tx.clone();
    std::thread::Builder::new()
        .name("voice".into())
        .spawn(move || work(rx, tap, ready_tx, locales, online, name, apps, heard))
        .map_err(|_| "engine".to_string())?;
    ready_rx.recv().map_err(|_| "engine".to_string())??;
    Ok(tx)
}

fn new_recognizer(locale: Option<&str>) -> Option<Retained<SFSpeechRecognizer>> {
    unsafe {
        match locale {
            Some(id) => {
                let locale =
                    NSLocale::initWithLocaleIdentifier(NSLocale::alloc(), &NSString::from_str(id));
                SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &locale)
            }
            None => SFSpeechRecognizer::init(SFSpeechRecognizer::alloc()),
        }
    }
}

/// What the Mac can do with a language.
pub struct Model {
    /// Such as "es-ES".
    pub id: String,
    /// The language's name, in the Mac's own language.
    pub name: String,
    /// The model is on this Mac, so nothing is sent anywhere.
    pub on_device: bool,
    /// Recognition works right now; online recognition also needs a network.
    pub available: bool,
}

/// None when the Mac can't recognize the language at all.
pub fn model(locale: Option<&str>) -> Option<Model> {
    let recognizer = new_recognizer(locale)?;
    let id = unsafe { recognizer.locale() }
        .localeIdentifier()
        .to_string();
    let name = NSLocale::currentLocale()
        .localizedStringForLocaleIdentifier(&NSString::from_str(&id))
        .to_string();
    Some(Model {
        id,
        name,
        on_device: unsafe { recognizer.supportsOnDeviceRecognition() },
        available: unsafe { recognizer.isAvailable() },
    })
}

/// A microphone is connected.
pub fn has_input() -> bool {
    let Some(audio) = (unsafe { AVMediaTypeAudio }) else {
        return false;
    };
    unsafe { AVCaptureDevice::defaultDeviceWithMediaType(audio) }.is_some()
}

/// The recognizer, and whether it works on this Mac only.
fn recognizer(
    locale: Option<&str>,
    online: bool,
) -> Result<(Retained<SFSpeechRecognizer>, bool), String> {
    let recognizer = new_recognizer(locale).ok_or("no-language")?;
    let on_device = unsafe { recognizer.supportsOnDeviceRecognition() };
    if !on_device && !online {
        return Err("no-model".into());
    }
    if !on_device && !unsafe { recognizer.isAvailable() } {
        return Err("unavailable".into());
    }
    Ok((recognizer, on_device))
}

/// The microphone, sending what it hears to `tap` as samples.
fn microphone(tap: Sender<Command>) -> Result<(Retained<AVAudioEngine>, Resampler), String> {
    const FAILED: &str = "engine";
    if !has_input() {
        return Err("no-input".into());
    }
    let engine = unsafe { AVAudioEngine::new() };
    let input = unsafe { engine.inputNode() };
    let format = unsafe { input.outputFormatForBus(0) };
    let resampler = Resampler::new(unsafe { format.sampleRate() }).ok_or(FAILED)?;
    let block = RcBlock::new(
        move |buffer: NonNull<AVAudioPCMBuffer>, _: NonNull<AVAudioTime>| {
            let buffer = unsafe { buffer.as_ref() };
            let channels = unsafe { buffer.floatChannelData() };
            if channels.is_null() {
                return;
            }
            let frames = unsafe { buffer.frameLength() } as usize;
            // The first channel is enough for speech.
            let first = unsafe { std::slice::from_raw_parts((*channels).as_ptr(), frames) };
            let _ = tap.send(Command::Samples(first.to_vec()));
        },
    );
    unsafe {
        input.installTapOnBus_bufferSize_format_block(0, 1024, None, RcBlock::as_ptr(&block));
        engine.prepare();
    }
    if unsafe { engine.startAndReturnError() }.is_err() {
        unsafe { input.removeTapOnBus(0) };
        return Err(FAILED.into());
    }
    Ok((engine, resampler))
}

/// The recognizers that work on this Mac. The first problem counts only when
/// there are none.
fn ears(locales: &[Option<String>], online: bool) -> Result<Vec<Ear>, String> {
    let mut found = Vec::new();
    let mut problem = None;
    for locale in locales {
        match recognizer(locale.as_deref(), online) {
            Ok((recognizer, on_device)) => found.push(Ear {
                recognizer,
                language: match locale.as_deref() {
                    Some(l) if l.starts_with("es") => "es",
                    Some(l) if l.starts_with("en") => "en",
                    _ => "",
                },
                on_device,
            }),
            Err(why) => {
                eprintln!("flash: not listening for {locale:?}: {why}");
                problem.get_or_insert(why);
            }
        }
    }
    match problem {
        Some(problem) if found.is_empty() => Err(problem),
        _ => Ok(found),
    }
}

#[allow(clippy::too_many_arguments)]
fn work(
    rx: Receiver<Command>,
    tap: Sender<Command>,
    ready: Sender<Result<(), String>>,
    locales: Vec<Option<String>>,
    online: bool,
    name: Option<String>,
    apps: Arc<Vec<String>>,
    heard: Arc<dyn Fn(Heard) + Send + Sync>,
) {
    let setup = ears(&locales, online).and_then(|ears| {
        // Results arrive on this queue, not the main thread.
        let queue = NSOperationQueue::new();
        for ear in &ears {
            unsafe { ear.recognizer.setQueue(&queue) };
        }
        let format = unsafe {
            AVAudioFormat::initStandardFormatWithSampleRate_channels(
                AVAudioFormat::alloc(),
                f64::from(RATE),
                1,
            )
        }
        .ok_or("engine")?;
        let (engine, resampler) = microphone(tap.clone())?;
        Ok((ears, queue, format, engine, resampler))
    });
    let (ears, _queue, format, mut engine, mut resampler) = match setup {
        Ok(parts) => {
            let _ = ready.send(Ok(()));
            parts
        }
        Err(message) => {
            let _ = ready.send(Err(message));
            return;
        }
    };
    let hints: Vec<Retained<NSString>> = flash_core::names::hints(name.as_deref(), &apps)
        .iter()
        .map(|h| NSString::from_str(h))
        .collect();
    let shared = Shared {
        format,
        hints: NSArray::from_retained_slice(&hints),
        apps,
        heard: heard.clone(),
        tell: tap.clone(),
    };
    let mut detector = Detector::new();
    let mut current: Option<Utterance> = None;
    // Requests that ended and are waiting for their final words.
    let mut finishing: Vec<Utterance> = Vec::new();
    let mut second: Option<Second> = None;
    // The language spoken last goes first.
    let mut main = 0;
    let mut count: u32 = 0;
    let mut warned = false;
    // The words of a request, unless another language should hear it too.
    let settle = |u: Utterance, second: &mut Option<Second>| -> Option<Reading> {
        let first = u.reading();
        let other = ears.iter().find(|e| e.language != u.language);
        let Some(other) = other.filter(|_| !first.clear()) else {
            return Some(first);
        };
        let said = Arc::new(Mutex::new(Said {
            ended: true,
            ..Said::default()
        }));
        let again = begin(other, &shared, said, true);
        for block in &u.audio {
            append(&again, &shared.format, block);
        }
        unsafe { again.request.endAudio() };
        let before = second.replace(Second {
            first,
            utterance: again,
            since: Instant::now(),
        });
        // Someone was quicker than the recognizer. Don't lose what they said.
        before.map(|b| {
            b.utterance.cancel();
            b.first
        })
    };
    let report = |reading: Reading, main: &mut usize| {
        if let Some(at) = ears
            .iter()
            .position(|e| e.language == reading.language && !reading.text.is_empty())
        {
            *main = at;
        }
        heard(Heard::Final(reading));
    };
    loop {
        if let Some(late) = second.take_if(|s| s.since.elapsed() > PATIENCE) {
            late.utterance.cancel();
            report(late.first, &mut main);
        }
        let samples = match rx.recv_timeout(SILENT) {
            Ok(Command::Samples(samples)) => samples,
            Ok(Command::Finished(id, problem)) => {
                if let Some(both) = second.take_if(|s| s.utterance.id == id) {
                    let other = both.utterance.reading();
                    report(both.first.or(other), &mut main);
                } else if let Some(at) = finishing.iter().position(|u| u.id == id) {
                    let u = finishing.remove(at);
                    match problem {
                        // Another language may still understand it.
                        Some(problem) if ears.len() < 2 => heard(Heard::Failed(problem)),
                        _ => {
                            if let Some(reading) = settle(u, &mut second) {
                                report(reading, &mut main);
                            }
                        }
                    }
                } else if let Some(problem) = problem {
                    if current.take_if(|u| u.id == id).is_some() {
                        heard(Heard::Failed(problem));
                    }
                }
                continue;
            }
            Ok(Command::Stop) | Err(RecvTimeoutError::Disconnected) => break,
            // Even a quiet room sends sound. None means macOS stopped the
            // microphone, for example when headphones were plugged in, so
            // start it again and keep listening.
            Err(RecvTimeoutError::Timeout) => {
                unsafe {
                    engine.stop();
                    engine.inputNode().removeTapOnBus(0);
                }
                match microphone(tap.clone()) {
                    Ok((fresh, fresh_resampler)) => {
                        eprintln!("flash: microphone restarted");
                        engine = fresh;
                        resampler = fresh_resampler;
                        warned = false;
                    }
                    Err(_) if !warned => {
                        warned = true;
                        heard(Heard::Failed("The microphone stopped.".into()));
                    }
                    Err(_) => {}
                }
                continue;
            }
        };
        for block in resampler.push(&samples) {
            count = count.wrapping_add(1);
            // The wave in the bar moves 25 times a second.
            if count % 2 == 0 {
                heard(Heard::Level(level(&block)));
            }
            match detector.push(&block) {
                Event::Start(blocks) => {
                    if let Some(u) = current.take() {
                        u.cancel();
                    }
                    let mut u = begin(&ears[main], &shared, Arc::default(), false);
                    for b in &blocks {
                        append(&u, &shared.format, b);
                    }
                    if ears.len() > 1 {
                        u.audio = blocks;
                    }
                    current = Some(u);
                }
                Event::Speech => {
                    // It stopped during a pause. Listen on, and keep the words.
                    let early =
                        current.take_if(|u| std::mem::take(&mut u.said.lock().unwrap().early));
                    if let Some(old) = early {
                        let ear = ears.iter().find(|e| e.language == old.language);
                        let ear = ear.unwrap_or(&ears[main]);
                        let mut u = begin(ear, &shared, old.said, false);
                        u.audio = old.audio;
                        current = Some(u);
                    }
                    if let Some(u) = &mut current {
                        append(u, &shared.format, &block);
                        if ears.len() > 1 {
                            u.audio.push(block);
                        }
                    }
                }
                Event::End => {
                    if let Some(u) = current.take() {
                        let finished = {
                            let mut said = u.said.lock().unwrap();
                            said.ended = true;
                            said.early
                        };
                        if finished {
                            if let Some(reading) = settle(u, &mut second) {
                                report(reading, &mut main);
                            }
                            continue;
                        }
                        append(&u, &shared.format, &block);
                        unsafe { u.request.endAudio() };
                        finishing.push(u);
                    }
                }
                Event::Noise => {
                    if let Some(u) = current.take() {
                        u.cancel();
                    }
                    heard(Heard::Partial(String::new()));
                }
                Event::Waiting | Event::Invalid => {}
            }
        }
    }
    // Stopped: release the microphone, and nothing more is reported.
    unsafe {
        engine.stop();
        engine.inputNode().removeTapOnBus(0);
    }
    let second = second.as_ref().map(|s| &s.utterance);
    for u in current.iter().chain(finishing.iter()).chain(second) {
        u.cancel();
    }
}

/// The recognizer's words. At the end of a part it has several ideas, and one
/// with a name Flash knows is the likeliest. Also how sure it is of each word.
fn read(result: &SFSpeechRecognitionResult, end: bool, apps: &[String]) -> (String, (f32, u32)) {
    let mut chosen = unsafe { result.bestTranscription() };
    if !end {
        return (
            unsafe { chosen.formattedString() }.to_string(),
            Default::default(),
        );
    }
    let ideas = unsafe { result.transcriptions() }.to_vec();
    let texts: Vec<String> = ideas
        .iter()
        .map(|idea| unsafe { idea.formattedString() }.to_string())
        .collect();
    if let Some(idea) = ideas.into_iter().nth(flash_core::names::pick(&texts, apps)) {
        chosen = idea;
    }
    let sure = unsafe { chosen.segments() }
        .iter()
        .map(|word| unsafe { word.confidence() })
        .filter(|sure| *sure > 0.0)
        .fold((0.0, 0), |(sum, count), sure| (sum + sure, count + 1));
    (unsafe { chosen.formattedString() }.to_string(), sure)
}

/// Starts turning sound into text. `quiet` keeps the words so far to itself.
fn begin(ear: &Ear, shared: &Shared, said: Arc<Mutex<Said>>, quiet: bool) -> Utterance {
    static COUNT: AtomicU64 = AtomicU64::new(0);
    let id = COUNT.fetch_add(1, Ordering::SeqCst);
    let request = unsafe { SFSpeechAudioBufferRecognitionRequest::new() };
    unsafe {
        request.setShouldReportPartialResults(true);
        // Never online when the Mac can do it itself.
        request.setRequiresOnDeviceRecognition(ear.on_device);
        request.setContextualStrings(&shared.hints);
    }
    let done = Arc::new(AtomicBool::new(false));
    let finished = done.clone();
    let spoken = said.clone();
    let (tell, heard, apps) = (
        shared.tell.clone(),
        shared.heard.clone(),
        shared.apps.clone(),
    );
    // The recognizer has no more to say. That's the request, unless the
    // person is still in the middle of it.
    let close = move |said: &Mutex<Said>, problem: Option<String>| {
        if problem.is_none() {
            let mut said = said.lock().unwrap();
            said.words.pause();
            said.early = !said.ended;
        }
        let _ = tell.send(Command::Finished(id, problem));
    };
    let handler = RcBlock::new(
        move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
            if finished.load(Ordering::SeqCst) {
                return;
            }
            if let Some(result) = unsafe { result.as_ref() } {
                let last = unsafe { result.isFinal() };
                // This marks the end of a part, usually a pause.
                let end = last || unsafe { result.speechRecognitionMetadata() }.is_some();
                let (text, sure) = read(result, end, &apps);
                let all = {
                    let mut said = spoken.lock().unwrap();
                    said.sure.0 += sure.0;
                    said.sure.1 += sure.1;
                    let all = said.words.hear(&text);
                    if end {
                        said.words.pause();
                    }
                    all
                };
                if last {
                    finished.store(true, Ordering::SeqCst);
                    close(&spoken, None);
                } else if !quiet {
                    heard(Heard::Partial(all));
                }
            } else if let Some(error) = unsafe { error.as_ref() } {
                finished.store(true, Ordering::SeqCst);
                let problem =
                    (error.code() != NO_SPEECH).then(|| error.localizedDescription().to_string());
                close(&spoken, problem);
            }
        },
    );
    let task = unsafe {
        ear.recognizer
            .recognitionTaskWithRequest_resultHandler(&request, &handler)
    };
    Utterance {
        id,
        language: ear.language,
        request,
        task,
        done,
        said,
        audio: Vec::new(),
    }
}

fn append(u: &Utterance, format: &AVAudioFormat, block: &[u8]) {
    let values = samples(block);
    let Ok(frames) = u32::try_from(values.len()) else {
        return;
    };
    let Some(buffer) = (unsafe {
        AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(AVAudioPCMBuffer::alloc(), format, frames)
    }) else {
        return;
    };
    unsafe {
        let channels = buffer.floatChannelData();
        if channels.is_null() {
            return;
        }
        let channel = (*channels).as_ptr();
        std::ptr::copy_nonoverlapping(values.as_ptr(), channel, values.len());
        buffer.setFrameLength(frames);
        u.request.appendAudioPCMBuffer(&buffer);
    }
}
