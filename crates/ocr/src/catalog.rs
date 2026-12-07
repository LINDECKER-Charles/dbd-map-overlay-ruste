//! Model catalogue: which ONNX models read which game language, and where to
//! download them from (`src/core/ocr/model-catalog.js`).

use std::borrow::Cow;
use std::fmt;

const HUGGINGFACE_BASE_URL: &str = "https://huggingface.co/PaddlePaddle";
/// Environment variable naming a static mirror of the unpacked model layout
/// (`<mirror>/<model-id>/inference.onnx` + `dict.txt`), tried first.
pub const MIRROR_ENV: &str = "OCR_MODEL_MIRROR";

/// Whether a model needs a character dictionary next to it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AssetKind {
    Detection,
    Recognition,
}

/// A downloadable model.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ModelAsset {
    /// Directory name under the models directory, and the upstream model name.
    pub id: Cow<'static, str>,
    pub kind: AssetKind,
    /// Official `*_onnx_infer.tar` archive.
    pub url: Cow<'static, str>,
    /// Size of the official archive. It is the download total shown when the
    /// server sends none, and 90 % of it is the floor below which an
    /// `inference.onnx` counts as truncated (the model is ~99 % of its archive).
    pub bytes: u64,
}

macro_rules! asset {
    ($id:literal, $kind:ident, $bytes:literal) => {
        ModelAsset {
            id: Cow::Borrowed($id),
            kind: AssetKind::$kind,
            url: Cow::Borrowed(concat!(
                "https://paddle-model-ecology.bj.bcebos.com/paddlex/official_inference_model/paddle3.0.0/",
                $id,
                "_onnx_infer.tar"
            )),
            bytes: $bytes,
        }
    };
}

/// The script-agnostic detection model, shared by every language.
pub const DETECTION_MODEL: ModelAsset = asset!("PP-OCRv5_mobile_det", Detection, 4_843_520);

/// A recognition model, one per script group.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum RecognitionKey {
    /// Latin + simplified/traditional Chinese + Japanese in one model.
    Default,
    Latin,
    Cyrillic,
    Korean,
    Thai,
}

/// Order tried when no specific language is configured: the Latin model covers
/// most locales, the others only run when it reads nothing.
pub const FALLBACK_ORDER: [RecognitionKey; 5] = [
    RecognitionKey::Latin,
    RecognitionKey::Cyrillic,
    RecognitionKey::Korean,
    RecognitionKey::Thai,
    RecognitionKey::Default,
];

impl RecognitionKey {
    pub const ALL: [Self; 5] = [Self::Default, Self::Latin, Self::Cyrillic, Self::Korean, Self::Thai];

    /// The upstream key (`default`, `latin`, …).
    pub const fn name(self) -> &'static str {
        match self {
            Self::Default => "default",
            Self::Latin => "latin",
            Self::Cyrillic => "cyrillic",
            Self::Korean => "korean",
            Self::Thai => "thai",
        }
    }

    pub fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|key| key.name() == name)
    }

    pub const fn model(self) -> ModelAsset {
        match self {
            Self::Default => asset!("PP-OCRv5_mobile_rec", Recognition, 16_701_440),
            Self::Latin => asset!("latin_PP-OCRv5_mobile_rec", Recognition, 8_069_120),
            Self::Cyrillic => asset!("cyrillic_PP-OCRv5_mobile_rec", Recognition, 8_079_360),
            Self::Korean => asset!("korean_PP-OCRv5_mobile_rec", Recognition, 13_537_280),
            Self::Thai => asset!("th_PP-OCRv5_mobile_rec", Recognition, 7_915_520),
        }
    }

    /// The models this key needs on disk: the shared detector, then its recogniser.
    pub const fn assets(self) -> [ModelAsset; 2] {
        [DETECTION_MODEL, self.model()]
    }
}

impl fmt::Display for RecognitionKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

/// Tesseract language codes (the values of the `ocrLanguage` setting) and the
/// model reading each. The Latin model drops Cyrillic and CJK; the Cyrillic one
/// still reads Latin names; only the default model reads Japanese and Chinese.
const LANGUAGES: [(&str, RecognitionKey); 14] = [
    ("eng", RecognitionKey::Latin),
    ("deu", RecognitionKey::Latin),
    ("fra", RecognitionKey::Latin),
    ("spa", RecognitionKey::Latin),
    ("ita", RecognitionKey::Latin),
    ("por", RecognitionKey::Latin),
    ("pol", RecognitionKey::Latin),
    ("tur", RecognitionKey::Latin),
    ("rus", RecognitionKey::Cyrillic),
    ("kor", RecognitionKey::Korean),
    ("tha", RecognitionKey::Thai),
    ("jpn", RecognitionKey::Default),
    ("chi_sim", RecognitionKey::Default),
    ("chi_tra", RecognitionKey::Default),
];

fn language_key(language: &str) -> Option<RecognitionKey> {
    let language = language.trim();
    LANGUAGES
        .iter()
        .find(|(code, _)| *code == language)
        .map(|&(_, key)| key)
}

/// Recognition models to try for `language`, most likely first: its own model,
/// or every script group (`all`, empty or unknown code).
pub fn recognition_keys_for(language: &str) -> Vec<RecognitionKey> {
    language_key(language).map_or_else(|| FALLBACK_ORDER.to_vec(), |key| vec![key])
}

/// Whether `language` maps to one specific model (`all` does not).
pub fn is_supported_language(language: &str) -> bool {
    language_key(language).is_some()
}

/// How a `Files` source ships the dictionary.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DictionaryFormat {
    /// Plain `dict.txt`, one class per line, space class included (mirror layout).
    Text,
    /// `PaddleX` `inference.yml`, `PostProcess.character_dict` without the space class.
    Yaml,
}

/// One place a model can be fetched from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ModelSource {
    /// `<base>/inference.onnx` and `<base>/<dictionary>` as two downloads.
    Files {
        label: String,
        base: String,
        dictionary: String,
        format: DictionaryFormat,
        attempts: u32,
    },
    /// The official ustar archive holding `inference.onnx` and `inference.yml`.
    Tar { label: String, url: String, attempts: u32 },
}

impl ModelSource {
    pub fn label(&self) -> &str {
        match self {
            Self::Files { label, .. } | Self::Tar { label, .. } => label,
        }
    }

    pub fn attempts(&self) -> u32 {
        match self {
            Self::Files { attempts, .. } | Self::Tar { attempts, .. } => *attempts,
        }
    }
}

/// Download sources for `asset`, in order: the mirror when configured, then
/// HuggingFace, then the official archive. The Paddle bucket is a China-hosted
/// CDN that some networks cannot reach; it stays the last resort.
pub fn sources_for_asset(asset: &ModelAsset, mirror: Option<&str>) -> Vec<ModelSource> {
    let mut sources = Vec::with_capacity(3);
    if let Some(mirror) = mirror.filter(|m| !m.is_empty()) {
        sources.push(ModelSource::Files {
            label: format!("mirror {mirror}"),
            base: format!("{}/{}", mirror.trim_end_matches('/'), asset.id),
            dictionary: "dict.txt".to_owned(),
            format: DictionaryFormat::Text,
            attempts: 2,
        });
    }
    sources.push(ModelSource::Files {
        label: format!("huggingface {}", asset.id),
        base: format!("{HUGGINGFACE_BASE_URL}/{}_onnx/resolve/main", asset.id),
        dictionary: "inference.yml".to_owned(),
        format: DictionaryFormat::Yaml,
        // Fewer tries than the archive: a dead HuggingFace must not hold the first run up for minutes.
        attempts: 2,
    });
    sources.push(ModelSource::Tar {
        label: "official archive".to_owned(),
        url: asset.url.to_string(),
        attempts: 3,
    });
    sources
}

/// [`sources_for_asset`] with the mirror read from [`MIRROR_ENV`].
pub fn default_sources(asset: &ModelAsset) -> Vec<ModelSource> {
    let mirror = std::env::var(MIRROR_ENV).ok();
    sources_for_asset(asset, mirror.as_deref())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_codes_map_to_their_script_group() {
        assert_eq!(recognition_keys_for("eng"), vec![RecognitionKey::Latin]);
        assert_eq!(recognition_keys_for("por"), vec![RecognitionKey::Latin]);
        assert_eq!(recognition_keys_for("rus"), vec![RecognitionKey::Cyrillic]);
        assert_eq!(recognition_keys_for("kor"), vec![RecognitionKey::Korean]);
        assert_eq!(recognition_keys_for("tha"), vec![RecognitionKey::Thai]);
        assert_eq!(recognition_keys_for("jpn"), vec![RecognitionKey::Default]);
        assert_eq!(recognition_keys_for("chi_tra"), vec![RecognitionKey::Default]);
        assert_eq!(
            recognition_keys_for(" deu "),
            vec![RecognitionKey::Latin],
            "codes are trimmed"
        );
    }

    #[test]
    fn unset_or_unknown_languages_fall_back_to_every_group_latin_first() {
        for language in ["all", "", "klingon"] {
            assert_eq!(recognition_keys_for(language), FALLBACK_ORDER.to_vec());
        }
        assert_eq!(FALLBACK_ORDER[0], RecognitionKey::Latin);
    }

    #[test]
    fn supported_languages() {
        for language in [
            "eng", "deu", "fra", "spa", "ita", "por", "pol", "tur", "rus", "kor", "tha", "jpn", "chi_sim", "chi_tra",
        ] {
            assert!(is_supported_language(language), "{language}");
        }
        assert!(!is_supported_language("all"));
    }

    #[test]
    fn every_group_needs_the_shared_detector_plus_its_recogniser() {
        for key in RecognitionKey::ALL {
            let [detection, recognition] = key.assets();
            assert_eq!(detection, DETECTION_MODEL);
            assert_eq!(recognition, key.model());
            assert!(recognition.url.ends_with(".tar"));
            assert_eq!(RecognitionKey::from_name(key.name()), Some(key));
        }
        assert_eq!(RecognitionKey::from_name("martian"), None);
        assert_eq!(
            RecognitionKey::Latin.model().url,
            "https://paddle-model-ecology.bj.bcebos.com/paddlex/official_inference_model/paddle3.0.0/latin_PP-OCRv5_mobile_rec_onnx_infer.tar"
        );
    }

    #[test]
    fn huggingface_comes_before_the_official_archive() {
        let asset = RecognitionKey::Latin.model();
        let sources = sources_for_asset(&asset, None);
        let ModelSource::Files { base, format, .. } = &sources[0] else {
            panic!("files source first")
        };
        assert_eq!(
            base,
            "https://huggingface.co/PaddlePaddle/latin_PP-OCRv5_mobile_rec_onnx/resolve/main"
        );
        assert_eq!(*format, DictionaryFormat::Yaml);
        assert_eq!(
            sources.last(),
            Some(&ModelSource::Tar {
                label: "official archive".into(),
                url: asset.url.to_string(),
                attempts: 3
            })
        );
    }

    #[test]
    fn a_configured_mirror_is_tried_first() {
        let asset = RecognitionKey::Latin.model();
        let sources = sources_for_asset(&asset, Some("https://example.test/ocr-models/"));
        let ModelSource::Files { base, format, .. } = &sources[0] else {
            panic!("mirror first")
        };
        assert_eq!(base, "https://example.test/ocr-models/latin_PP-OCRv5_mobile_rec");
        assert_eq!(*format, DictionaryFormat::Text);
        let ModelSource::Files { base, .. } = &sources[1] else {
            panic!("then huggingface")
        };
        assert!(base.contains("huggingface.co"));
        assert_eq!(
            sources_for_asset(&asset, Some("")).len(),
            2,
            "an empty mirror is no mirror"
        );
    }

    #[test]
    fn kinds_and_retry_budgets() {
        assert_eq!(DETECTION_MODEL.kind, AssetKind::Detection);
        assert!(
            RecognitionKey::ALL
                .iter()
                .all(|k| k.model().kind == AssetKind::Recognition)
        );
        let sources = sources_for_asset(&RecognitionKey::Latin.model(), None);
        assert!(
            sources[0].attempts() < sources[1].attempts(),
            "HuggingFace falls through to the bucket quickly"
        );
    }
}
