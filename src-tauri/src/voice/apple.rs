//! The Mac's own speech recognition. Audio is only ever recognized on this
//! Mac: a language without an on-device model is refused, never sent to Apple.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

use block2::RcBlock;
use flash_core::speech::{samples, Detector, Event, RATE};
use objc2::rc::Retained;
use objc2::runtime::Bool;
use objc2::AllocAnyThread;
use objc2_av_foundation::{AVAuthorizationStatus, AVCaptureDevice, AVMediaTypeAudio};
use objc2_avf_audio::{AVAudioFormat, AVAudioPCMBuffer};
use objc2_foundation::{NSArray, NSError, NSLocale, NSOperationQueue, NSString};
use objc2_speech::{
    SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognitionTask,
    SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus,
};

use super::{Command, Heard, Permission};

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

/// One spoken request on its way to text.
struct Utterance {
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
    task: Retained<SFSpeechRecognitionTask>,
    /// Set once it has reported, or when it is no longer wanted.
    done: Arc<AtomicBool>,
}

impl Utterance {
    fn cancel(&self) {
        self.done.store(true, Ordering::SeqCst);
        unsafe { self.task.cancel() };
    }
}

/// Starts recognizing in its own thread. `locale` is a language such as
/// "en-US"; None follows the Mac's own language settings. `hints` are words
/// that are likely to be said, such as the name Flash answers to.
pub fn listen(
    locale: Option<String>,
    hints: Vec<String>,
    heard: Arc<dyn Fn(Heard) + Send + Sync>,
) -> Result<Sender<Command>, String> {
    let (tx, rx) = channel();
    let (ready_tx, ready_rx) = channel();
    std::thread::Builder::new()
        .name("voice".into())
        .spawn(move || work(rx, ready_tx, locale, hints, heard))
        .map_err(|_| "Voice couldn’t start.".to_string())?;
    ready_rx
        .recv()
        .map_err(|_| "Voice couldn’t start.".to_string())??;
    Ok(tx)
}

fn recognizer(locale: Option<&str>) -> Result<Retained<SFSpeechRecognizer>, String> {
    let recognizer = unsafe {
        match locale {
            Some(id) => {
                let locale = NSLocale::initWithLocaleIdentifier(NSLocale::alloc(), &NSString::from_str(id));
                SFSpeechRecognizer::initWithLocale(SFSpeechRecognizer::alloc(), &locale)
            }
            None => SFSpeechRecognizer::init(SFSpeechRecognizer::alloc()),
        }
    }
    .ok_or("This Mac can’t turn this language into text. Choose another language in Settings, or type instead.")?;
    if !unsafe { recognizer.supportsOnDeviceRecognition() } {
        return Err("This Mac has no on-device speech model for this language yet. Turn on Dictation in System Settings › Keyboard, wait for it to download, then try again.".into());
    }
    Ok(recognizer)
}

fn work(
    rx: Receiver<Command>,
    ready: Sender<Result<(), String>>,
    locale: Option<String>,
    hints: Vec<String>,
    heard: Arc<dyn Fn(Heard) + Send + Sync>,
) {
    let setup = recognizer(locale.as_deref()).and_then(|recognizer| {
        // Results arrive on this queue, not the main thread.
        let queue = NSOperationQueue::new();
        unsafe { recognizer.setQueue(&queue) };
        let format = unsafe {
            AVAudioFormat::initStandardFormatWithSampleRate_channels(
                AVAudioFormat::alloc(),
                f64::from(RATE),
                1,
            )
        }
        .ok_or("Voice couldn’t start.")?;
        Ok((recognizer, queue, format))
    });
    let (recognizer, _queue, format) = match setup {
        Ok(parts) => {
            let _ = ready.send(Ok(()));
            parts
        }
        Err(message) => {
            let _ = ready.send(Err(message));
            return;
        }
    };
    let hints: Vec<Retained<NSString>> = hints.iter().map(|h| NSString::from_str(h)).collect();
    let hints = NSArray::from_retained_slice(&hints);
    let mut detector = Detector::new();
    let mut current: Option<Utterance> = None;
    // Requests that ended and are waiting for their final words.
    let mut finishing: Vec<Utterance> = Vec::new();
    while let Ok(command) = rx.recv() {
        finishing.retain(|u| !u.done.load(Ordering::SeqCst));
        match command {
            Command::Pause => {
                detector.reset();
                if let Some(u) = current.take() {
                    u.cancel();
                }
            }
            Command::Audio(block) => match detector.push(&block) {
                Event::Start(blocks) => {
                    if let Some(u) = current.take() {
                        u.cancel();
                    }
                    let u = begin(&recognizer, &hints, heard.clone());
                    for b in &blocks {
                        append(&u, &format, b);
                    }
                    current = Some(u);
                }
                Event::Speech => {
                    if let Some(u) = &current {
                        append(u, &format, &block);
                    }
                }
                Event::End => {
                    if let Some(u) = current.take() {
                        append(&u, &format, &block);
                        unsafe { u.request.endAudio() };
                        finishing.push(u);
                    }
                }
                Event::Waiting | Event::Invalid => {}
            },
        }
    }
    // Stopped: nothing more is reported.
    for u in current.iter().chain(finishing.iter()) {
        u.cancel();
    }
}

fn begin(
    recognizer: &SFSpeechRecognizer,
    hints: &NSArray<NSString>,
    heard: Arc<dyn Fn(Heard) + Send + Sync>,
) -> Utterance {
    let request = unsafe { SFSpeechAudioBufferRecognitionRequest::new() };
    unsafe {
        request.setShouldReportPartialResults(true);
        request.setRequiresOnDeviceRecognition(true);
        request.setContextualStrings(hints);
    }
    let done = Arc::new(AtomicBool::new(false));
    let finished = done.clone();
    let handler = RcBlock::new(
        move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
            if finished.load(Ordering::SeqCst) {
                return;
            }
            if let Some(result) = unsafe { result.as_ref() } {
                let text = unsafe { result.bestTranscription().formattedString() }.to_string();
                if unsafe { result.isFinal() } {
                    finished.store(true, Ordering::SeqCst);
                    heard(Heard::Final(text));
                } else {
                    heard(Heard::Partial(text));
                }
            } else if let Some(error) = unsafe { error.as_ref() } {
                finished.store(true, Ordering::SeqCst);
                if error.code() == NO_SPEECH {
                    heard(Heard::Final(String::new()));
                } else {
                    heard(Heard::Failed(error.localizedDescription().to_string()));
                }
            }
        },
    );
    let task = unsafe { recognizer.recognitionTaskWithRequest_resultHandler(&request, &handler) };
    Utterance {
        request,
        task,
        done,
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
