//! CTC character dictionaries: from a `PaddleX` `inference.yml`, or from the
//! `dict.txt` the store writes next to each recognition model.

use yaml_rust2::{Yaml, YamlLoader};

/// The class every PP-OCRv5 recogniser is trained with after the listed
/// characters; `PaddleX`'s `inference.yml` omits it.
const SPACE_CLASS: &str = " ";

/// Reads `PostProcess.character_dict` and appends the space class. `Ok(None)`
/// when the yml has no dictionary (detection models).
pub(crate) fn read_yaml_dictionary(yml: &[u8]) -> Result<Option<Vec<String>>, String> {
    let text = std::str::from_utf8(yml).map_err(|e| format!("inference.yml is not UTF-8: {e}"))?;
    let documents = YamlLoader::load_from_str(text).map_err(|e| format!("inference.yml is not valid YAML: {e}"))?;
    let Some(document) = documents.first() else {
        return Ok(None);
    };
    let entries = &document["PostProcess"]["character_dict"];
    if entries.is_badvalue() || entries.is_null() {
        return Ok(None);
    }
    let Yaml::Array(entries) = entries else {
        return Err("inference.yml has a malformed PostProcess.character_dict".to_owned());
    };
    let mut dictionary = entries.iter().map(scalar_string).collect::<Result<Vec<_>, _>>()?;
    dictionary.push(SPACE_CLASS.to_owned());
    Ok(Some(dictionary))
}

/// `String(value)` of a YAML scalar. `PyYAML` quotes every ambiguous character
/// (`'0'`, `'!'`, `''''`), so non-string scalars only come from hand-written files.
fn scalar_string(value: &Yaml) -> Result<String, String> {
    match value {
        Yaml::String(s) | Yaml::Real(s) => Ok(s.clone()),
        Yaml::Integer(i) => Ok(i.to_string()),
        Yaml::Boolean(b) => Ok(b.to_string()),
        Yaml::Null => Ok("null".to_owned()),
        _ => Err("inference.yml has a malformed PostProcess.character_dict".to_owned()),
    }
}

/// Splits a `dict.txt` on `\n` / `\r\n`. The last line is the space class and
/// is kept as is: nothing is trimmed.
pub(crate) fn parse_text_dictionary(text: &str) -> Vec<String> {
    text.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_owned())
        .collect()
}

/// The `dict.txt` form of a dictionary, without a trailing newline.
pub(crate) fn format_text_dictionary(dictionary: &[String]) -> String {
    dictionary.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn yaml_dictionary_gets_the_trailing_space_class() {
        let yml = "Global:\n  model_name: tiny_rec\nPostProcess:\n  name: CTCLabelDecode\n  character_dict:\n  - a\n  - b\n  - c\n";
        assert_eq!(
            read_yaml_dictionary(yml.as_bytes()).unwrap().unwrap(),
            ["a", "b", "c", " "]
        );
    }

    #[test]
    fn quoted_ambiguous_entries_stay_strings() {
        let yml = "PostProcess:\n  character_dict:\n  - '0'\n  - '!'\n  - ''''\n  - 'true'\n  - '1.5'\n";
        assert_eq!(
            read_yaml_dictionary(yml.as_bytes()).unwrap().unwrap(),
            ["0", "!", "'", "true", "1.5", " "]
        );
    }

    #[test]
    fn anchors_and_aliases_elsewhere_in_the_file_are_fine() {
        let yml = "Hpi:\n  a: &id001\n    - x\n  b: *id001\nPostProcess:\n  character_dict:\n  - z\n";
        assert_eq!(read_yaml_dictionary(yml.as_bytes()).unwrap().unwrap(), ["z", " "]);
    }

    #[test]
    fn detection_yml_has_no_dictionary() {
        assert_eq!(
            read_yaml_dictionary(b"Global:\n  model_name: det\nPreProcess: {}\n").unwrap(),
            None
        );
    }

    #[test]
    fn a_malformed_dictionary_is_rejected() {
        let err = read_yaml_dictionary(b"PostProcess:\n  character_dict:\n    a: b\n").unwrap_err();
        assert!(err.contains("malformed PostProcess.character_dict"), "{err}");
    }

    #[test]
    fn text_dictionary_round_trips_and_splits_crlf() {
        let dictionary: Vec<String> = ["a", "b", "c", " "].map(String::from).to_vec();
        assert_eq!(parse_text_dictionary(&format_text_dictionary(&dictionary)), dictionary);
        assert_eq!(parse_text_dictionary("a\r\nb\r\nc\r\n "), dictionary);
    }
}
