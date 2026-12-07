//! ONNX Runtime binding: the process-wide environment, session loading and
//! the det + rec pipeline run on those sessions.

use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock, PoisonError, Weak};

use dbd_detector::{DownloadProgress, OcrError, OcrErrorCode};
use ort::environment::Environment;
use ort::logging::LogLevel;
use ort::session::Session;
use ort::value::Tensor;

use crate::catalog::{DETECTION_MODEL, ModelAsset, RecognitionKey};
use crate::detection;
use crate::engine::{OcrService, ServiceFactory};
use crate::raster::RgbImage;
use crate::recognition::{self, INPUT_HEIGHT};
use crate::result::{OcrItem, OcrOutput, group_lines};
use crate::store::ModelStore;

static ENVIRONMENT: OnceLock<Result<Environment, String>> = OnceLock::new();

/// The ONNX Runtime environment, created once. ORT logs only errors, routed to `tracing`.
fn environment() -> Result<&'static Environment, OcrError> {
    ENVIRONMENT
        .get_or_init(|| {
            let environment = ort::init().with_name("dbd-ocr").build().map_err(|e| e.to_string())?;
            environment.set_log_level(LogLevel::Error);
            Ok(environment)
        })
        .as_ref()
        .map_err(|cause| OcrError {
            code: OcrErrorCode::OcrNativeLoadFailed,
            model_id: None,
            message: format!("ONNX Runtime could not be initialised: {cause}"),
        })
}

/// CPU session with ONNX Runtime's default options, like `InferenceSession.create(buffer)`.
fn load_session(path: &Path) -> Result<Session, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    Session::builder(environment().map_err(|e| e.message)?)
        .map_err(|e| e.to_string())?
        .commit_from_memory(&bytes)
        .map_err(|e| e.to_string())
}

/// Static size of input dimension `index`, when the model fixes it.
fn fixed_input_dimension(session: &Session, index: usize) -> Option<usize> {
    let shape = session.inputs().first()?.dtype().tensor_shape()?;
    shape
        .get(index)
        .and_then(|&d| usize::try_from(d).ok())
        .filter(|&d| d > 0)
}

fn ocr_error(message: impl Into<String>) -> OcrError {
    OcrError {
        code: OcrErrorCode::OcrError,
        model_id: None,
        message: message.into(),
    }
}

type SharedSession = Arc<Mutex<Session>>;

/// One detection + recognition session pair with the recogniser's dictionary.
pub(crate) struct OnnxService {
    detection: SharedSession,
    recognition: Session,
    dictionary: Vec<String>,
    detection_input: Option<(usize, usize)>,
    recognition_width: Option<usize>,
}

impl OnnxService {
    fn detect(&self, image: &RgbImage) -> Result<Vec<crate::result::TextBox>, OcrError> {
        let params = detection::resize_params(image.width, image.height, self.detection_input);
        let input = detection::preprocess(image, &params);
        let tensor = Tensor::from_array(([1, 3, params.dst_height, params.dst_width], input))
            .map_err(|e| ocr_error(format!("detection input: {e}")))?;
        let mut session = self.detection.lock().unwrap_or_else(PoisonError::into_inner);
        let output_name = session.outputs().first().map(|o| o.name().to_owned());
        let outputs = session
            .run(ort::inputs![tensor])
            .map_err(|e| ocr_error(format!("detection inference: {e}")))?;
        let value = output_name
            .and_then(|name| outputs.get(&name))
            .ok_or_else(|| ocr_error("detection output tensor not found"))?;
        let (shape, data) = value
            .try_extract_tensor::<f32>()
            .map_err(|e| ocr_error(format!("detection output: {e}")))?;
        let well_formed = shape.len() == 4
            && shape[0] == 1
            && shape[1] >= 1
            && usize::try_from(shape[2]).ok() == Some(params.dst_height)
            && usize::try_from(shape[3]).ok() == Some(params.dst_width);
        if !well_formed {
            return Err(ocr_error(format!(
                "detection output tensor shape {:?} must be DB maps in [1,C,{},{}] layout",
                &**shape, params.dst_height, params.dst_width
            )));
        }
        Ok(detection::postprocess(data, &params))
    }

    /// Runs the recogniser on one prepared input and decodes it.
    fn read_line(&mut self, input: recognition::RecognitionInput) -> Result<recognition::Decoded, OcrError> {
        let tensor = Tensor::from_array(([1, 3, INPUT_HEIGHT, input.width], input.data))
            .map_err(|e| ocr_error(format!("recognition input: {e}")))?;
        let outputs = self
            .recognition
            .run(ort::inputs![tensor])
            .map_err(|e| ocr_error(format!("recognition inference: {e}")))?;
        // The last `[1|-1, T > 0, C > 1]` float output holds the CTC probabilities.
        let is_ctc = |shape: &[i64]| shape.len() == 3 && matches!(shape[0], 1 | -1) && shape[1] > 0 && shape[2] > 1;
        let name = outputs
            .iter()
            .filter(|(_, value)| value.try_extract_tensor::<f32>().is_ok_and(|(shape, _)| is_ctc(shape)))
            .map(|(name, _)| name.to_owned())
            .last()
            .ok_or_else(|| ocr_error("recognition CTC output not found"))?;
        let (shape, data) = outputs[name.as_str()]
            .try_extract_tensor::<f32>()
            .map_err(|e| ocr_error(format!("recognition output: {e}")))?;
        let (steps, classes) = (shape[1] as usize, shape[2] as usize);
        recognition::ctc_decode(data, steps, classes, &self.dictionary).map_err(|e| ocr_error(e.to_string()))
    }
}

impl OcrService for OnnxService {
    fn recognize(&mut self, image: &RgbImage) -> Result<OcrOutput, OcrError> {
        let mut boxes = self.detect(image)?;
        boxes.retain(|b| b.width > 0 && b.height > 0);
        recognition::sort_reading_order(&mut boxes);
        let max_wh_ratio = recognition::max_wh_ratio(&boxes);
        let mut items = Vec::with_capacity(boxes.len());
        for bounds in boxes {
            // The reference fails the whole frame on a degenerate quad; skipping it keeps the other lines.
            let Some(crop) = image.crop_rotated(bounds.points) else {
                tracing::debug!(?bounds, "skipping a degenerate text box");
                continue;
            };
            let input = recognition::prepare_input(&crop, max_wh_ratio, self.recognition_width);
            let decoded = self.read_line(input)?;
            items.push(OcrItem {
                text: decoded.text,
                confidence: decoded.confidence,
                bounds,
            });
        }
        Ok(group_lines(items))
    }
}

/// Builds [`OnnxService`]s from the model store. The detection session is
/// shared by every script group alive at the same time; it is released with
/// the last service using it.
pub(crate) struct OnnxFactory {
    store: Arc<ModelStore>,
    detection: Mutex<Weak<Mutex<Session>>>,
}

impl OnnxFactory {
    pub fn new(store: Arc<ModelStore>) -> Self {
        Self {
            store,
            detection: Mutex::new(Weak::new()),
        }
    }

    pub fn store(&self) -> &Arc<ModelStore> {
        &self.store
    }

    fn detection_session(&self, model: &Path) -> Result<SharedSession, OcrError> {
        let mut cached = self.detection.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(session) = cached.upgrade() {
            return Ok(session);
        }
        let session = Arc::new(Mutex::new(self.load_or_discard(&DETECTION_MODEL, model)?));
        *cached = Arc::downgrade(&session);
        Ok(session)
    }

    /// Loads a session; a model the runtime rejects is deleted so the next attempt downloads it again.
    fn load_or_discard(&self, asset: &ModelAsset, model: &Path) -> Result<Session, OcrError> {
        load_session(model).map_err(|cause| {
            if let Err(e) = self.store.remove(&asset.id) {
                tracing::warn!(model = %asset.id, error = %e, "could not delete a rejected OCR model");
            }
            OcrError {
                code: OcrErrorCode::OcrModelCorrupt,
                model_id: Some(asset.id.to_string()),
                message: format!(
                    "OCR model \"{}\" could not be loaded and was removed for re-download: {cause}",
                    asset.id
                ),
            }
        })
    }
}

impl ServiceFactory for OnnxFactory {
    type Service = OnnxService;

    fn create(
        &self,
        key: RecognitionKey,
        on_progress: &(dyn Fn(DownloadProgress) + Sync),
    ) -> Result<OnnxService, OcrError> {
        environment()?;
        let [detection_asset, recognition_asset] = key.assets();
        let (detection_model, recognition_model) = std::thread::scope(|scope| {
            let detection = scope.spawn(|| self.store.ensure(&detection_asset, on_progress));
            let recognition = self.store.ensure(&recognition_asset, on_progress);
            let detection = detection
                .join()
                .unwrap_or_else(|_| Err(ocr_error("detection model download panicked")));
            (detection, recognition)
        });
        let (detection_model, recognition_model) = (detection_model?, recognition_model?);

        let detection = self.detection_session(&detection_model.model_path)?;
        let recognition = self.load_or_discard(&recognition_asset, &recognition_model.model_path)?;
        let dictionary = recognition_model.dictionary.unwrap_or_default();
        let classes = recognition
            .outputs()
            .first()
            .and_then(|o| o.dtype().tensor_shape())
            .and_then(|shape| shape.get(2).copied())
            .and_then(|c| usize::try_from(c).ok());
        if let Some(classes) = classes.filter(|&c| dictionary.len() + 1 != c) {
            drop(recognition);
            if let Err(e) = self.store.remove(&recognition_asset.id) {
                tracing::warn!(model = %recognition_asset.id, error = %e, "could not delete a mismatched OCR model");
            }
            return Err(OcrError {
                code: OcrErrorCode::OcrModelCorrupt,
                model_id: Some(recognition_asset.id.to_string()),
                message: format!(
                    "OCR model \"{key}\" has {classes} output classes but {} dictionary entries; it was removed for re-download",
                    dictionary.len()
                ),
            });
        }
        let detection_input = {
            let session = detection.lock().unwrap_or_else(PoisonError::into_inner);
            fixed_input_dimension(&session, 2).zip(fixed_input_dimension(&session, 3))
        };
        let recognition_width = fixed_input_dimension(&recognition, 3);
        tracing::info!(%key, dictionary = dictionary.len(), ?classes, "OCR sessions ready");
        Ok(OnnxService {
            detection,
            recognition,
            dictionary,
            detection_input,
            recognition_width,
        })
    }
}
