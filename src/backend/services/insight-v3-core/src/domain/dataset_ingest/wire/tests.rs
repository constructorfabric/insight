use serde_json::json;

use super::*;

fn keys(records: &[Submitted]) -> Vec<&str> {
    records.iter().map(|record| record.key.as_str()).collect()
}

#[test]
fn a_content_type_names_its_format_with_or_without_parameters() {
    let cases = [
        ("application/json", Some(Format::JsonArray)),
        ("application/json; charset=utf-8", Some(Format::JsonArray)),
        ("Application/X-NDJSON", Some(Format::Ndjson)),
        ("text/plain", None),
        ("", None),
    ];

    for (value, expected) in cases {
        assert_eq!(
            Format::of_content_type(value),
            expected,
            "content type: {value:?}"
        );
    }
}

#[test]
fn both_formats_read_the_same_records() -> Result<(), DecodeError> {
    let array = br#"[{"key":"a","raw_data":{"n":1}},{"key":"b","raw_data":[2]}]"#;
    let lines = b"{\"key\":\"a\",\"raw_data\":{\"n\":1}}\n\n{\"key\":\"b\",\"raw_data\":[2]}\n";

    let from_array = decode(Format::JsonArray, array)?;
    let from_lines = decode(Format::Ndjson, lines)?;

    assert_eq!(keys(&from_array), ["a", "b"]);
    assert_eq!(keys(&from_lines), ["a", "b"]);
    assert_eq!(from_lines[1].raw_data, json!([2]));
    Ok(())
}

#[test]
fn a_bad_record_refuses_the_body_and_names_where_it_is() {
    let cases: [(Format, &[u8], DecodeError); 5] = [
        (
            Format::JsonArray,
            br#"{"key":"a","raw_data":1}"#,
            DecodeError::NotAnArray,
        ),
        (
            Format::JsonArray,
            br#"[{"raw_data":1}]"#,
            DecodeError::NotAnArray,
        ),
        (
            Format::Ndjson,
            b"{\"key\":\"a\",\"raw_data\":1}\nnot json\n",
            DecodeError::BadLine { line: 2 },
        ),
        (
            Format::Ndjson,
            b"{\"key\":\"a\",\"raw_data\":1,\"tenant\":\"x\"}",
            DecodeError::BadLine { line: 1 },
        ),
        (Format::Ndjson, b"\xff\xfe", DecodeError::NotText),
    ];

    for (format, body, expected) in cases {
        assert_eq!(
            decode(format, body).err().as_ref(),
            Some(&expected),
            "should refuse: {expected}"
        );
    }
}
