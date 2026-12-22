use mtg_kernel_json::{from_str, Value};
use serde::Deserialize;
use std::fmt::Debug;

fn compare<'a, T: Deserialize<'a> + Debug + PartialEq>(input: &'a str) -> Option<T> {
    match (from_str::<T>(input), serde_json::from_str::<T>(input)) {
        (Ok(actual), Ok(expected)) => {
            assert_eq!(actual, expected);
            Some(actual)
        }
        (Err(actual), Err(expected)) => {
            assert_eq!(actual.to_string(), expected.to_string());
            assert_eq!(actual.line(), expected.line());
            assert_eq!(actual.column(), expected.column());
            assert_eq!(actual.classify(), expected.classify());
            None
        }
        mismatch => panic!("readers disagree on {input:?}: {mismatch:?}"),
    }
}

#[test]
fn repository_documents_and_trailing_data() {
    for input in [
        include_str!("../../data/agent_bridge_v1/manifest.json"),
        include_str!("../../data/pauper_sideboard_policy_v1.json"),
    ] {
        let parsed = compare::<Value>(input).unwrap();
        assert_eq!(
            mtg_kernel_json::to_vec(&parsed).unwrap(),
            serde_json::to_vec(&serde_json::from_str::<Value>(input).unwrap()).unwrap()
        );
        assert!(compare::<Value>(&format!("{input}\n null")).is_none());
    }
}

#[derive(Debug, Deserialize, PartialEq)]
#[serde(deny_unknown_fields)]
struct Record<'a> {
    label: &'a str,
    count: u32,
}

#[test]
fn borrowing_escapes_and_data_errors() {
    let input = r#"{"label":"café 🃏","count":1}"#;
    let record = compare::<Record>(input).unwrap();
    assert_eq!(record.label.as_ptr(), input[10..].as_ptr());
    for invalid in [
        r#"{"label":"\u0061","count":1}"#,
        r#"{"label":"x","count":-1}"#,
        r#"{"label":"x","count":0,"count":2}"#,
        r#"{"label":"x","other":0}"#,
        "{}",
    ] {
        assert!(compare::<Record>(invalid).is_none());
    }
    assert_eq!(compare::<String>(r#""a\n\uD83C\uDCCF""#).unwrap(), "a\n🃏");
}

#[cfg(feature = "float_roundtrip")]
#[test]
fn float_roundtrip_reaches_serde_json() {
    // The default serde_json parser rounds this value incorrectly.
    let text = "6.6924491164e-260";
    assert_eq!(
        from_str::<f64>(text).unwrap().to_bits(),
        text.parse::<f64>().unwrap().to_bits()
    );
}

#[test]
fn number_bits() {
    for input in [
        "-0.0",
        "0.1000000000000000055511151231257827021181583404541015625",
        "1.0000000596046448",
        "5e-324",
        "1.7976931348623157e308",
        "18446744073709551616",
        "1e400",
        "1e-",
    ] {
        assert_eq!(
            compare::<f64>(input).map(f64::to_bits),
            serde_json::from_str::<f64>(input).ok().map(f64::to_bits)
        );
        assert_eq!(
            compare::<f32>(input).map(f32::to_bits),
            serde_json::from_str::<f32>(input).ok().map(f32::to_bits)
        );
    }
}

#[test]
fn syntax_eof_and_recursion_limit() {
    for input in [
        "",
        " \n\t",
        "null false",
        "[\n  \"é\",\n  1,]",
        "\"a\u{1}b\"",
        r#""\uD800""#,
        r#""\uDC00""#,
        r#""\uXYZ0""#,
        r#""\u123"#,
        r#"{"key": ["#,
    ] {
        assert!(compare::<Value>(input).is_none());
    }
    for depth in [127, 128, 256] {
        let input = format!("{}0{}", "[".repeat(depth), "]".repeat(depth));
        assert_eq!(compare::<Value>(&input).is_some(), depth < 128);
    }
}

#[test]
fn kernel_uses_the_slice_reader_for_text() {
    let manifest: toml::Table = include_str!("../../mtg-kernel/Cargo.toml").parse().unwrap();
    for section in ["dependencies", "build-dependencies"] {
        let dependency = &manifest[section]["serde_json"];
        assert_eq!(dependency["package"].as_str(), Some(env!("CARGO_PKG_NAME")));
        assert_eq!(dependency["path"].as_str(), Some("../mtg-kernel-json"));
    }

    assert!(manifest["dependencies"]["serde_json"]["features"]
        .as_array()
        .unwrap()
        .iter()
        .any(|feature| feature.as_str() == Some("float_roundtrip")));

    // Compare the actual deserializer types without depending on their names.
    #[derive(Debug, PartialEq)]
    struct Reader(&'static str);
    impl<'de> Deserialize<'de> for Reader {
        fn deserialize<D: serde::Deserializer<'de>>(de: D) -> Result<Self, D::Error> {
            <()>::deserialize(de)?;
            Ok(Self(std::any::type_name::<D>()))
        }
    }
    let reader = from_str::<Reader>("null").unwrap();
    assert_eq!(reader, serde_json::from_slice::<Reader>(b"null").unwrap());
    assert_ne!(reader, serde_json::from_str::<Reader>("null").unwrap());
}
