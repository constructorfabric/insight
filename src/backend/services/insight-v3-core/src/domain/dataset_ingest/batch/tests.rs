use serde_json::json;

use super::*;

fn sent(key: &str) -> Submitted {
    Submitted {
        key: key.to_owned(),
        raw_data: json!({ "key": key }),
    }
}

fn name(value: &str) -> DefinitionId {
    DefinitionId::parse(value).unwrap_or_else(|error| panic!("the name parses: {error}"))
}

#[test]
fn a_batch_keeps_its_records_in_the_order_sent() {
    let batch = Batch::parse(vec![sent("b"), sent("a")], 10)
        .unwrap_or_else(|error| panic!("the batch parses: {error}"));

    let keys: Vec<_> = batch
        .into_records()
        .into_iter()
        .map(|(key, _)| key.0)
        .collect();
    assert_eq!(keys, ["b", "a"]);
}

#[test]
fn a_batch_outside_its_limits_is_refused_whole() {
    let long = "k".repeat(MAX_KEY_BYTES + 1);
    let cases = [
        (vec![], BatchError::Empty),
        (
            vec![sent("a"), sent("b"), sent("c"), sent("d")],
            BatchError::TooMany { sent: 4, max: 3 },
        ),
        (vec![sent("a"), sent("")], BatchError::BadKey { index: 1 }),
        (vec![sent(&long)], BatchError::BadKey { index: 0 }),
        (vec![sent("a\nb")], BatchError::BadKey { index: 0 }),
        (
            vec![sent("a"), sent("b"), sent("a")],
            BatchError::RepeatedKey { index: 2 },
        ),
    ];

    for (records, expected) in cases {
        let refused = Batch::parse(records, 3).err();

        assert_eq!(
            refused.as_ref(),
            Some(&expected),
            "should refuse: {expected}"
        );
    }
}

#[test]
fn a_key_names_the_same_record_each_time_and_only_in_its_dataset() {
    let key = RecordKey::parse("order-1").unwrap_or_else(|| panic!("the key parses"));
    let other = RecordKey::parse("order-2").unwrap_or_else(|| panic!("the key parses"));

    assert_eq!(key.id_in(&name("orders")), key.id_in(&name("orders")));
    assert_ne!(key.id_in(&name("orders")), other.id_in(&name("orders")));
    assert_ne!(key.id_in(&name("orders")), key.id_in(&name("refunds")));
}
