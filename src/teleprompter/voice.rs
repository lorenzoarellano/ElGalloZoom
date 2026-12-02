//! macOS voice follow: any connected microphone (AVCaptureSession) → on-device speech
//! recognition (SFSpeechRecognizer) → `Follower` → the panel scrolls to the word you're on.
//!
//! Main thread only, except the audio callback (capture queue), which only feeds the
//! current recognition request and the level meter. Results reach the panel as
//! `VoiceEvent`s that `mac.rs` drains on its timer, so nothing here re-enters the panel.

use super::follow::Follower;
use block::ConcreteBlock;
use objc::declare::ClassDecl;
use objc::runtime::{Class, Object, Sel, BOOL, NO, YES};
use objc::{class, msg_send, sel, sel_impl};
use std::cell::RefCell;
use std::ffi::{c_char, c_void, CStr};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Mutex, Once};
use std::time::Instant;

#[link(name = "AVFoundation", kind = "framework")]
extern "C" {
    static AVMediaTypeAudio: *mut Object;
}

extern "C" {
    static _dispatch_main_q: c_void;
    fn dispatch_async_f(queue: *const c_void, context: *mut c_void, work: unsafe extern "C" fn(*mut c_void));
    fn dispatch_queue_create(label: *const c_char, attr: *mut c_void) -> *mut c_void;
}

/// Recognition tasks are restarted this often so hypotheses stay short and fresh.
const TASK_SECS: u64 = 50;
/// SFSpeechRecognitionTaskHint.dictation
const HINT_DICTATION: isize = 1;

#[derive(Debug, Clone, PartialEq)]
pub enum VoiceEvent {
    /// Listening started (microphone name, on-device?) or stopped.
    Listening { on: bool, mic: String, on_device: bool },
    /// Next word to read (script word index).
    Word(usize),
    /// Something to tell you (permission missing, mic unplugged…).
    Note(String),
}

/// A microphone you can pick.
#[derive(Debug, Clone, PartialEq)]
pub struct Mic {
    pub id: String,
    pub name: String,
    pub is_default: bool,
}

static EVENTS: Mutex<Vec<VoiceEvent>> = Mutex::new(Vec::new());
/// Current SFSpeechAudioBufferRecognitionRequest (retained), fed from the capture queue.
static REQUEST: Mutex<usize> = Mutex::new(0);
/// Input level 0..1 (f32 bits).
static LEVEL: AtomicU32 = AtomicU32::new(0);

fn emit(e: VoiceEvent) {
    if let Ok(mut q) = EVENTS.lock() {
        q.push(e);
    }
}

/// Events since the last call (drained by the panel's timer).
pub fn take_events() -> Vec<VoiceEvent> {
    EVENTS.lock().map(|mut q| std::mem::take(&mut *q)).unwrap_or_default()
}

pub fn level() -> f32 {
    f32::from_bits(LEVEL.load(Ordering::Relaxed))
}

struct Voice {
    listening: bool,
    session: *mut Object,
    device: *mut Object,
    recognizer: *mut Object,
    task: *mut Object,
    on_device: bool,
    task_started: Instant,
    follower: Follower,
    hints: Vec<String>,
    /// What to start once a permission prompt is answered.
    wanted: Option<(String, String)>,
    checks: u32,
}

thread_local! {
    static VOICE: RefCell<Voice> = RefCell::new(Voice {
        listening: false,
        session: null_mut(),
        device: null_mut(),
        recognizer: null_mut(),
        task: null_mut(),
        on_device: false,
        task_started: Instant::now(),
        follower: Follower::default(),
        hints: Vec::new(),
        wanted: None,
        checks: 0,
    });
}

fn with_voice<T>(f: impl FnOnce(&mut Voice) -> T) -> Option<T> {
    VOICE.with(|v| v.try_borrow_mut().ok().map(|mut v| f(&mut v)))
}

// ------------------------------------------------------------------ public API (main thread)

pub fn is_listening() -> bool {
    with_voice(|v| v.listening).unwrap_or(false)
}

/// The script's spoken words (follow targets) and distinctive words (recognition hints).
pub fn set_script(tokens: Vec<String>, hints: Vec<String>) {
    with_voice(|v| {
        v.follower.set_words(tokens);
        v.hints = hints;
    });
}

/// Where you are now (you scrolled by hand, or listening starts here).
pub fn set_pos(word: usize) {
    with_voice(|v| v.follower.set_pos(word));
}

pub fn start(mic_id: &str, locale: &str) {
    with_voice(|v| v.start(mic_id, locale));
}

pub fn stop() {
    with_voice(|v| v.stop());
}

/// Restarts with new settings if listening.
pub fn restart_if_listening(mic_id: &str, locale: &str) {
    with_voice(|v| {
        if v.listening {
            v.stop();
            v.start(mic_id, locale);
        }
    });
}

/// Called ~60×/s by the panel: keeps tasks fresh and handles an unplugged microphone.
pub fn tick(mic_id: &str, locale: &str) {
    with_voice(|v| {
        if !v.listening {
            return;
        }
        if v.task_started.elapsed().as_secs() >= TASK_SECS {
            unsafe { v.start_task() };
        }
        v.checks = v.checks.wrapping_add(1);
        if v.checks % 60 == 0 && !v.device.is_null() {
            let connected: BOOL = unsafe { msg_send![v.device, isConnected] };
            if connected == NO {
                emit(VoiceEvent::Note("Se desconectó el micrófono: cambio al predeterminado".into()));
                v.stop();
                v.start(mic_id, locale);
            }
        }
    });
}

/// Every microphone macOS sees right now (built-in, USB, Bluetooth, iPhone, virtual…).
pub fn list_mics() -> Vec<Mic> {
    unsafe {
        let default: *mut Object = msg_send![class!(AVCaptureDevice), defaultDeviceWithMediaType: AVMediaTypeAudio];
        let default_id = if default.is_null() { String::new() } else { device_id(default) };
        let arr: *mut Object = msg_send![class!(AVCaptureDevice), devicesWithMediaType: AVMediaTypeAudio];
        if arr.is_null() {
            return Vec::new();
        }
        let n: usize = msg_send![arr, count];
        (0..n)
            .map(|i| {
                let d: *mut Object = msg_send![arr, objectAtIndex: i];
                let id = device_id(d);
                let name: *mut Object = msg_send![d, localizedName];
                Mic { is_default: id == default_id, id, name: rust_string(name) }
            })
            .collect()
    }
}

// ------------------------------------------------------------------ implementation

impl Voice {
    fn start(&mut self, mic_id: &str, locale: &str) {
        if self.listening {
            return;
        }
        unsafe {
            // Speech recognition permission.
            let status: isize = msg_send![class!(SFSpeechRecognizer), authorizationStatus];
            match status {
                3 => {}
                0 => {
                    self.wanted = Some((mic_id.to_string(), locale.to_string()));
                    let blk = ConcreteBlock::new(|_status: isize| retry_on_main()).copy();
                    let _: () = msg_send![class!(SFSpeechRecognizer), requestAuthorization: &*blk];
                    emit(VoiceEvent::Note("Acepta el permiso de reconocimiento de voz".into()));
                    return;
                }
                _ => {
                    emit(VoiceEvent::Note(
                        "Sin permiso de reconocimiento de voz: actívalo en Ajustes del Sistema → Privacidad y seguridad → Reconocimiento de voz".into(),
                    ));
                    return;
                }
            }
            // Microphone permission.
            let status: isize = msg_send![class!(AVCaptureDevice), authorizationStatusForMediaType: AVMediaTypeAudio];
            match status {
                3 => {}
                0 => {
                    self.wanted = Some((mic_id.to_string(), locale.to_string()));
                    let blk = ConcreteBlock::new(|_granted: BOOL| retry_on_main()).copy();
                    let _: () = msg_send![
                        class!(AVCaptureDevice),
                        requestAccessForMediaType: AVMediaTypeAudio
                        completionHandler: &*blk
                    ];
                    emit(VoiceEvent::Note("Acepta el permiso del micrófono".into()));
                    return;
                }
                _ => {
                    emit(VoiceEvent::Note(
                        "Sin permiso de micrófono: actívalo en Ajustes del Sistema → Privacidad y seguridad → Micrófono".into(),
                    ));
                    return;
                }
            }

            // Device: the chosen one if it's connected, otherwise the system default.
            let mut device: *mut Object = null_mut();
            if !mic_id.is_empty() {
                device = msg_send![class!(AVCaptureDevice), deviceWithUniqueID: ns_string(mic_id)];
                if device.is_null() {
                    emit(VoiceEvent::Note("Ese micrófono no está conectado: uso el predeterminado".into()));
                }
            }
            if device.is_null() {
                device = msg_send![class!(AVCaptureDevice), defaultDeviceWithMediaType: AVMediaTypeAudio];
            }
            if device.is_null() {
                emit(VoiceEvent::Note("No hay ningún micrófono conectado".into()));
                return;
            }

            // Recognizer for the language.
            let ns_locale: *mut Object = msg_send![class!(NSLocale), localeWithLocaleIdentifier: ns_string(locale)];
            let rec: *mut Object = msg_send![class!(SFSpeechRecognizer), alloc];
            let rec: *mut Object = msg_send![rec, initWithLocale: ns_locale];
            if rec.is_null() {
                emit(VoiceEvent::Note(format!("El reconocimiento de voz no está disponible en {locale}")));
                return;
            }
            let available: BOOL = msg_send![rec, isAvailable];
            if available == NO {
                let _: () = msg_send![rec, release];
                emit(VoiceEvent::Note("El reconocimiento de voz no está disponible ahora mismo".into()));
                return;
            }
            let on_device: BOOL = msg_send![rec, supportsOnDeviceRecognition];
            let _: () = msg_send![rec, setDefaultTaskHint: HINT_DICTATION];

            // Capture session: device → audio data output → our delegate.
            let delegate: *mut Object = msg_send![delegate_class(), new];
            let session: *mut Object = msg_send![class!(AVCaptureSession), new];
            let input: *mut Object = msg_send![
                class!(AVCaptureDeviceInput),
                deviceInputWithDevice: device
                error: null_mut::<*mut Object>()
            ];
            let can_add: BOOL = if input.is_null() { NO } else { msg_send![session, canAddInput: input] };
            if can_add == NO {
                let _: () = msg_send![session, release];
                let _: () = msg_send![rec, release];
                emit(VoiceEvent::Note("No pude abrir ese micrófono".into()));
                return;
            }
            let _: () = msg_send![session, addInput: input];
            let output: *mut Object = msg_send![class!(AVCaptureAudioDataOutput), new];
            let queue = dispatch_queue_create(c"egz.voice.capture".as_ptr(), null_mut());
            let _: () = msg_send![output, setSampleBufferDelegate: delegate queue: queue];
            let _: () = msg_send![session, addOutput: output];
            let _: () = msg_send![output, release];
            let _: () = msg_send![session, startRunning];

            let _: *mut Object = msg_send![device, retain];
            self.session = session;
            self.device = device;
            self.recognizer = rec;
            self.on_device = on_device != NO;
            self.listening = true;
            self.wanted = None;
            DELEGATE.with(|d| *d.borrow_mut() = delegate);
            self.start_task();

            let name: *mut Object = msg_send![device, localizedName];
            emit(VoiceEvent::Listening { on: true, mic: rust_string(name), on_device: self.on_device });
        }
    }

    /// A fresh recognition task (the previous one is cancelled; its late results are ignored).
    unsafe fn start_task(&mut self) {
        let req: *mut Object = msg_send![class!(SFSpeechAudioBufferRecognitionRequest), new];
        let _: () = msg_send![req, setShouldReportPartialResults: YES];
        if self.on_device {
            let _: () = msg_send![req, setRequiresOnDeviceRecognition: YES];
        }
        let _: () = msg_send![req, setTaskHint: HINT_DICTATION];
        let responds: BOOL = msg_send![req, respondsToSelector: sel!(setAddsPunctuation:)];
        if responds != NO {
            let _: () = msg_send![req, setAddsPunctuation: NO];
        }
        if !self.hints.is_empty() {
            let items: Vec<*mut Object> = self.hints.iter().map(|h| ns_string(h)).collect();
            let arr: *mut Object = msg_send![class!(NSArray), arrayWithObjects: items.as_ptr() count: items.len()];
            let _: () = msg_send![req, setContextualStrings: arr];
        }

        let old_req = std::mem::replace(&mut *REQUEST.lock().unwrap_or_else(|e| e.into_inner()), req as usize);
        if old_req != 0 {
            let old = old_req as *mut Object;
            let _: () = msg_send![old, endAudio];
            let _: () = msg_send![old, release];
        }
        if !self.task.is_null() {
            let _: () = msg_send![self.task, cancel];
            let _: () = msg_send![self.task, release];
        }
        let delegate = DELEGATE.with(|d| *d.borrow());
        let task: *mut Object = msg_send![self.recognizer, recognitionTaskWithRequest: req delegate: delegate];
        let _: *mut Object = msg_send![task, retain];
        self.task = task;
        self.task_started = Instant::now();
    }

    fn stop(&mut self) {
        self.wanted = None;
        if !self.listening {
            return;
        }
        unsafe {
            let old_req = std::mem::replace(&mut *REQUEST.lock().unwrap_or_else(|e| e.into_inner()), 0);
            if old_req != 0 {
                let old = old_req as *mut Object;
                let _: () = msg_send![old, endAudio];
                let _: () = msg_send![old, release];
            }
            if !self.task.is_null() {
                let _: () = msg_send![self.task, cancel];
                let _: () = msg_send![self.task, release];
                self.task = null_mut();
            }
            if !self.session.is_null() {
                let _: () = msg_send![self.session, stopRunning];
                let _: () = msg_send![self.session, release];
                self.session = null_mut();
            }
            for obj in [&mut self.recognizer, &mut self.device] {
                if !obj.is_null() {
                    let _: () = msg_send![*obj, release];
                    *obj = null_mut();
                }
            }
        }
        self.listening = false;
        LEVEL.store(0f32.to_bits(), Ordering::Relaxed);
        emit(VoiceEvent::Listening { on: false, mic: String::new(), on_device: false });
    }

    fn on_hypothesis(&mut self, task: *mut Object, text: &str) {
        if task != self.task || !self.listening {
            return; // a cancelled task's late result
        }
        if let Some(w) = self.follower.hear(text) {
            emit(VoiceEvent::Word(w));
        }
    }

    fn on_task_finished(&mut self, task: *mut Object) {
        if task == self.task && self.listening {
            unsafe { self.start_task() };
        }
    }
}

thread_local! {
    static DELEGATE: RefCell<*mut Object> = const { RefCell::new(null_mut()) };
}

/// A permission prompt was answered: try again on the main thread.
fn retry_on_main() {
    unsafe extern "C" fn work(_: *mut c_void) {
        with_voice(|v| {
            if let Some((mic, locale)) = v.wanted.take() {
                v.start(&mic, &locale);
            }
        });
    }
    unsafe { dispatch_async_f(&_dispatch_main_q as *const c_void, null_mut(), work) };
}

// ------------------------------------------------------------------ delegate class

fn delegate_class() -> &'static Class {
    static REGISTER: Once = Once::new();
    REGISTER.call_once(|| unsafe {
        let mut decl = ClassDecl::new("EGZVoiceDelegate", class!(NSObject)).expect("EGZVoiceDelegate");
        decl.add_method(
            sel!(captureOutput:didOutputSampleBuffer:fromConnection:),
            on_sample as extern "C" fn(&Object, Sel, *mut Object, *mut c_void, *mut Object),
        );
        decl.add_method(
            sel!(speechRecognitionTask:didHypothesizeTranscription:),
            on_hypothesize as extern "C" fn(&Object, Sel, *mut Object, *mut Object),
        );
        decl.add_method(
            sel!(speechRecognitionTask:didFinishSuccessfully:),
            on_finished as extern "C" fn(&Object, Sel, *mut Object, BOOL),
        );
        decl.register();
    });
    Class::get("EGZVoiceDelegate").expect("EGZVoiceDelegate registered")
}

/// Capture queue: level meter + feed the recognizer.
extern "C" fn on_sample(_: &Object, _: Sel, _output: *mut Object, sample: *mut c_void, connection: *mut Object) {
    unsafe {
        let channels: *mut Object = msg_send![connection, audioChannels];
        if !channels.is_null() {
            let ch: *mut Object = msg_send![channels, firstObject];
            if !ch.is_null() {
                let db: f32 = msg_send![ch, averagePowerLevel];
                let level = ((db + 50.0) / 50.0).clamp(0.0, 1.0);
                LEVEL.store(level.to_bits(), Ordering::Relaxed);
            }
        }
        if let Ok(req) = REQUEST.lock() {
            if *req != 0 {
                let r = *req as *mut Object;
                let _: () = msg_send![r, appendAudioSampleBuffer: sample];
            }
        }
    }
}

extern "C" fn on_hypothesize(_: &Object, _: Sel, task: *mut Object, transcription: *mut Object) {
    let text = unsafe {
        let s: *mut Object = msg_send![transcription, formattedString];
        rust_string(s)
    };
    with_voice(|v| v.on_hypothesis(task, &text));
}

extern "C" fn on_finished(_: &Object, _: Sel, task: *mut Object, _ok: BOOL) {
    with_voice(|v| v.on_task_finished(task));
}

// ------------------------------------------------------------------ helpers

unsafe fn device_id(d: *mut Object) -> String {
    let id: *mut Object = msg_send![d, uniqueID];
    rust_string(id)
}

unsafe fn ns_string(s: &str) -> *mut Object {
    let obj: *mut Object = msg_send![class!(NSString), alloc];
    let obj: *mut Object = msg_send![
        obj,
        initWithBytes: s.as_ptr() as *const c_void
        length: s.len()
        encoding: 4usize
    ];
    msg_send![obj, autorelease]
}

unsafe fn rust_string(ns: *mut Object) -> String {
    if ns.is_null() {
        return String::new();
    }
    let p: *const c_char = msg_send![ns, UTF8String];
    if p.is_null() {
        String::new()
    } else {
        CStr::from_ptr(p).to_string_lossy().into_owned()
    }
}
