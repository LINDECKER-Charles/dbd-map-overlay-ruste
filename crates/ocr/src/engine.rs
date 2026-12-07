//! Session lifecycle (`src/core/ocr/ocr-engine.js`): one service per script
//! group, created lazily and cached; frames read one at a time; `dispose`
//! releases everything without waiting for downloads.

use std::collections::HashMap;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::{Arc, Mutex, PoisonError};

use dbd_detector::{DownloadProgress, OcrError, OcrErrorCode};

use crate::catalog::{RecognitionKey, recognition_keys_for};
use crate::raster::RgbImage;
use crate::result::OcrOutput;

/// Message of the error returned to frames that were waiting when the engine was disposed.
pub const DISPOSED_MESSAGE: &str = "the OCR engine was disposed while this frame was waiting";

/// Language used until `prepare` is called: every script group.
const DEFAULT_LANGUAGE: &str = "all";

/// Detection + recognition for one script group. Dropping it releases its sessions.
pub(crate) trait OcrService: Send {
    fn recognize(&mut self, image: &RgbImage) -> Result<OcrOutput, OcrError>;
}

/// Creates services, downloading their models first when needed.
pub(crate) trait ServiceFactory: Send + Sync {
    type Service: OcrService;

    fn create(
        &self,
        key: RecognitionKey,
        on_progress: &(dyn Fn(DownloadProgress) + Sync),
    ) -> Result<Self::Service, OcrError>;
}

type Shared<S> = Arc<Mutex<S>>;
/// A lazily filled service; its lock is held while the service is created, so a
/// script group is never built twice concurrently.
type Slot<S> = Arc<Mutex<Option<Shared<S>>>>;

struct State<S> {
    language: String,
    /// Bumped by `dispose`; frames queued under an older epoch are dropped.
    epoch: u64,
    slots: HashMap<RecognitionKey, Slot<S>>,
}

pub(crate) struct Engine<F: ServiceFactory> {
    factory: F,
    state: Mutex<State<F::Service>>,
    /// Serialises frames: one inference at a time, in arrival order of the lock.
    frames: Mutex<()>,
}

impl<F: ServiceFactory> Engine<F> {
    pub fn new(factory: F) -> Self {
        Self {
            factory,
            state: Mutex::new(State {
                language: DEFAULT_LANGUAGE.to_owned(),
                epoch: 0,
                slots: HashMap::new(),
            }),
            frames: Mutex::new(()),
        }
    }

    pub fn factory(&self) -> &F {
        &self.factory
    }

    fn state(&self) -> std::sync::MutexGuard<'_, State<F::Service>> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Selects the language and loads (downloading if needed) each of its script groups in turn.
    pub fn prepare(&self, language: &str, on_progress: &(dyn Fn(DownloadProgress) + Sync)) -> Result<(), OcrError> {
        let language = language.trim().to_owned();
        self.state().language.clone_from(&language);
        for key in recognition_keys_for(&language) {
            self.service(key, on_progress)?;
        }
        Ok(())
    }

    /// Reads `image` with the current language. With several script groups the
    /// first non-empty result wins; when all read nothing, the first one is returned.
    pub fn recognize(&self, image: &RgbImage) -> Result<OcrOutput, OcrError> {
        let (epoch, language) = {
            let state = self.state();
            (state.epoch, state.language.clone())
        };
        let _turn = self.frames.lock().unwrap_or_else(PoisonError::into_inner);
        let mut first = None;
        for key in recognition_keys_for(&language) {
            self.ensure_live(epoch)?;
            let service = self.service(key, &|_| {})?;
            self.ensure_live(epoch)?;
            let output = self.run(key, &service, image)?;
            if !output.items.is_empty() {
                return Ok(output);
            }
            first.get_or_insert(output);
        }
        Ok(first.unwrap_or_default())
    }

    /// Releases every session. A frame being read finishes first (it holds its
    /// service); frames still queued fail; a service still downloading is
    /// released as soon as it is built.
    pub fn dispose(&self) {
        let slots = {
            let mut state = self.state();
            state.epoch += 1;
            std::mem::take(&mut state.slots)
        };
        drop(slots);
    }

    fn ensure_live(&self, epoch: u64) -> Result<(), OcrError> {
        if self.state().epoch == epoch {
            Ok(())
        } else {
            Err(OcrError {
                code: OcrErrorCode::OcrError,
                model_id: None,
                message: DISPOSED_MESSAGE.to_owned(),
            })
        }
    }

    fn service(
        &self,
        key: RecognitionKey,
        on_progress: &(dyn Fn(DownloadProgress) + Sync),
    ) -> Result<Shared<F::Service>, OcrError> {
        let slot = Arc::clone(self.state().slots.entry(key).or_default());
        let mut cell = slot.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(service) = cell.as_ref() {
            return Ok(Arc::clone(service));
        }
        // A failure leaves the slot empty: the next call retries.
        let service = Arc::new(Mutex::new(self.factory.create(key, on_progress)?));
        *cell = Some(Arc::clone(&service));
        Ok(service)
    }

    /// Runs one service. A panic inside it drops the service (the next frame
    /// rebuilds it) and fails this frame, like a crashed upstream worker.
    fn run(&self, key: RecognitionKey, service: &Shared<F::Service>, image: &RgbImage) -> Result<OcrOutput, OcrError> {
        let mut guard = service.lock().unwrap_or_else(PoisonError::into_inner);
        match catch_unwind(AssertUnwindSafe(|| guard.recognize(image))) {
            Ok(result) => result,
            Err(panic) => {
                drop(guard);
                self.evict(key, service);
                let reason = panic
                    .downcast_ref::<&str>()
                    .map(ToString::to_string)
                    .or_else(|| panic.downcast_ref::<String>().cloned())
                    .unwrap_or_default();
                tracing::error!(%key, %reason, "OCR inference panicked; its sessions are dropped");
                Err(OcrError {
                    code: OcrErrorCode::OcrWorkerFailed,
                    model_id: Some(key.model().id.to_string()),
                    message: format!("OCR inference crashed: {reason}"),
                })
            }
        }
    }

    fn evict(&self, key: RecognitionKey, service: &Shared<F::Service>) {
        let slot = self.state().slots.get(&key).cloned();
        if let Some(slot) = slot {
            let mut cell = slot.lock().unwrap_or_else(PoisonError::into_inner);
            if cell.as_ref().is_some_and(|current| Arc::ptr_eq(current, service)) {
                *cell = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::mpsc;
    use std::thread;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::geometry::Point;
    use crate::result::{OcrItem, TextBox};

    type Log = Arc<Mutex<Vec<String>>>;

    struct FakeService {
        name: String,
        log: Log,
        delay: Duration,
        text: &'static str,
        panics: bool,
    }

    impl OcrService for FakeService {
        fn recognize(&mut self, _: &RgbImage) -> Result<OcrOutput, OcrError> {
            self.log.lock().unwrap().push(format!("{}:recognize:start", self.name));
            thread::sleep(self.delay);
            assert!(!self.panics, "inference bug");
            self.log.lock().unwrap().push(format!("{}:recognize:end", self.name));
            let items = if self.text.is_empty() {
                Vec::new()
            } else {
                vec![OcrItem {
                    text: self.text.to_owned(),
                    confidence: 1.0,
                    bounds: TextBox {
                        x: 0,
                        y: 0,
                        width: 1,
                        height: 1,
                        points: [Point::default(); 4],
                    },
                }]
            };
            Ok(OcrOutput {
                items,
                text: self.text.to_owned(),
            })
        }
    }

    impl Drop for FakeService {
        fn drop(&mut self) {
            self.log.lock().unwrap().push(format!("{}:destroy", self.name));
        }
    }

    type CreateFn = dyn Fn(RecognitionKey, usize) -> Result<(), OcrError> + Send + Sync;

    struct FakeFactory {
        log: Log,
        created: AtomicUsize,
        delay: Duration,
        /// Runs before each creation (index from 0); may block or fail.
        before_create: Box<CreateFn>,
        text_for: fn(RecognitionKey) -> &'static str,
        panics: bool,
    }

    impl FakeFactory {
        fn new(log: &Log) -> Self {
            Self {
                log: Arc::clone(log),
                created: AtomicUsize::new(0),
                delay: Duration::ZERO,
                before_create: Box::new(|_, _| Ok(())),
                text_for: |_| "x",
                panics: false,
            }
        }
    }

    impl ServiceFactory for FakeFactory {
        type Service = FakeService;

        fn create(&self, key: RecognitionKey, _: &(dyn Fn(DownloadProgress) + Sync)) -> Result<FakeService, OcrError> {
            let index = self.created.fetch_add(1, Ordering::SeqCst);
            (self.before_create)(key, index)?;
            Ok(FakeService {
                name: format!("s{index}"),
                log: Arc::clone(&self.log),
                delay: self.delay,
                text: (self.text_for)(key),
                panics: self.panics,
            })
        }
    }

    fn pixel() -> RgbImage {
        RgbImage::new(1, 1, vec![0, 0, 0])
    }

    fn entries(log: &Log) -> Vec<String> {
        log.lock().unwrap().clone()
    }

    /// Blocks until `entry` is logged: tests synchronise on what happened, not
    /// on how long a loaded CI runner takes to start a thread.
    fn wait_for(log: &Log, entry: &str) {
        let deadline = Instant::now() + Duration::from_secs(10);
        while !entries(log).iter().any(|e| e == entry) {
            assert!(Instant::now() < deadline, "timed out waiting for {entry}");
            thread::sleep(Duration::from_millis(1));
        }
    }

    #[test]
    fn dispose_destroys_the_sessions_and_the_next_frame_creates_new_ones() {
        let log = Log::default();
        let engine = Engine::new(FakeFactory::new(&log));
        engine.prepare("eng", &|_| {}).unwrap();
        engine.recognize(&pixel()).unwrap();
        engine.dispose();
        assert!(entries(&log).contains(&"s0:destroy".to_owned()));

        engine.recognize(&pixel()).unwrap();
        assert_eq!(engine.factory().created.load(Ordering::SeqCst), 2);
        assert!(!entries(&log).contains(&"s1:destroy".to_owned()));
    }

    #[test]
    fn dispose_waits_for_the_frame_being_read() {
        let log = Log::default();
        let engine = Arc::new(Engine::new(FakeFactory {
            delay: Duration::from_millis(80),
            ..FakeFactory::new(&log)
        }));
        engine.prepare("eng", &|_| {}).unwrap();
        let reader = thread::spawn({
            let engine = Arc::clone(&engine);
            move || engine.recognize(&pixel())
        });
        wait_for(&log, "s0:recognize:start");
        engine.dispose();
        reader.join().unwrap().unwrap();
        assert_eq!(entries(&log), ["s0:recognize:start", "s0:recognize:end", "s0:destroy"]);
    }

    #[test]
    fn dispose_does_not_wait_for_a_model_still_downloading_and_frees_it_on_arrival() {
        let log = Log::default();
        let (downloading, download_started) = mpsc::channel::<()>();
        let (release, gate) = mpsc::channel::<()>();
        let gate = Mutex::new(gate);
        let factory = FakeFactory {
            before_create: Box::new(move |_, _| {
                downloading.send(()).ok();
                gate.lock().unwrap().recv().ok();
                Ok(())
            }),
            ..FakeFactory::new(&log)
        };
        let engine = Arc::new(Engine::new(factory));
        let preparing = thread::spawn({
            let engine = Arc::clone(&engine);
            move || engine.prepare("eng", &|_| {})
        });
        // The slot is registered before the download starts: dispose must find it.
        download_started.recv().unwrap();
        let started = Instant::now();
        engine.dispose();
        assert!(
            started.elapsed() < Duration::from_millis(50),
            "dispose must not wait for the download"
        );

        release.send(()).unwrap();
        preparing.join().unwrap().unwrap();
        assert_eq!(entries(&log), ["s0:destroy"], "the late session must still be released");
    }

    #[test]
    fn frames_queued_before_dispose_are_dropped_without_creating_sessions() {
        let log = Log::default();
        let engine = Arc::new(Engine::new(FakeFactory {
            delay: Duration::from_millis(400),
            ..FakeFactory::new(&log)
        }));
        engine.prepare("eng", &|_| {}).unwrap();
        let spawn_frame = || {
            let engine = Arc::clone(&engine);
            thread::spawn(move || engine.recognize(&pixel()))
        };
        let first = spawn_frame();
        wait_for(&log, "s0:recognize:start");
        let queued = spawn_frame();
        // Nothing observable marks the second frame as queued behind the first:
        // leave it ample time, well inside the first frame's 400 ms.
        thread::sleep(Duration::from_millis(150));
        engine.dispose();

        first.join().unwrap().unwrap();
        let err = queued.join().unwrap().unwrap_err();
        assert_eq!(
            (err.code, err.message.as_str()),
            (OcrErrorCode::OcrError, DISPOSED_MESSAGE)
        );
        assert_eq!(
            engine.factory().created.load(Ordering::SeqCst),
            1,
            "a dropped frame must not load a session"
        );
    }

    #[test]
    fn a_failed_session_load_is_not_cached() {
        let log = Log::default();
        let factory = FakeFactory {
            before_create: Box::new(|_, index| {
                if index == 0 {
                    Err(OcrError {
                        code: OcrErrorCode::OcrModelDownloadFailed,
                        model_id: None,
                        message: "boom".into(),
                    })
                } else {
                    Ok(())
                }
            }),
            ..FakeFactory::new(&log)
        };
        let engine = Engine::new(factory);
        assert_eq!(
            engine.prepare("eng", &|_| {}).unwrap_err().code,
            OcrErrorCode::OcrModelDownloadFailed
        );
        engine.prepare("eng", &|_| {}).unwrap();
        assert_eq!(engine.factory().created.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn a_crashed_inference_fails_its_frame_and_the_next_one_rebuilds_the_service() {
        let log = Log::default();
        let engine = Engine::new(FakeFactory {
            panics: true,
            ..FakeFactory::new(&log)
        });
        engine.prepare("eng", &|_| {}).unwrap();
        let err = engine.recognize(&pixel()).unwrap_err();
        assert_eq!(err.code, OcrErrorCode::OcrWorkerFailed);
        assert!(
            entries(&log).contains(&"s0:destroy".to_owned()),
            "the crashed service is dropped"
        );
        let _ = engine.recognize(&pixel());
        assert_eq!(engine.factory().created.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn all_tries_the_script_groups_in_order_and_keeps_the_first_non_empty_result() {
        let log = Log::default();
        let factory = FakeFactory {
            text_for: |key| if key == RecognitionKey::Korean { "kor" } else { "" },
            ..FakeFactory::new(&log)
        };
        let engine = Engine::new(factory);
        let output = engine.recognize(&pixel()).unwrap();
        assert_eq!(output.text, "kor");
        assert_eq!(
            engine.factory().created.load(Ordering::SeqCst),
            3,
            "latin, cyrillic, then korean"
        );

        let nothing = Engine::new(FakeFactory {
            text_for: |_| "",
            ..FakeFactory::new(&log)
        });
        nothing.prepare("all", &|_| {}).unwrap();
        assert_eq!(nothing.recognize(&pixel()).unwrap(), OcrOutput::default());
        assert_eq!(nothing.factory().created.load(Ordering::SeqCst), 5);
    }

    #[test]
    fn a_language_specific_engine_only_loads_its_group() {
        let log = Log::default();
        let engine = Engine::new(FakeFactory::new(&log));
        engine.prepare(" rus ", &|_| {}).unwrap();
        engine.recognize(&pixel()).unwrap();
        assert_eq!(engine.factory().created.load(Ordering::SeqCst), 1);
    }
}
