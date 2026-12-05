use serde_json::json;

use super::*;

fn heading(text: &str) -> Item {
    Item::Heading(HeadingItem {
        heading: text.to_owned(),
    })
}

fn widget(name: &str) -> Item {
    Item::Widget(WidgetItem {
        widget: name.to_owned(),
        size: None,
    })
}

fn sized(name: &str, size: WidgetSize) -> Item {
    Item::Widget(WidgetItem {
        widget: name.to_owned(),
        size: Some(size),
    })
}

fn refusal(body: &Value) -> String {
    match check(body) {
        Ok(()) => panic!("should refuse: {body}"),
        Err(error) => error.to_string(),
    }
}

#[test]
fn a_board_names_its_widgets_in_either_form() {
    assert_eq!(
        widgets(&json!({ "widgets": ["one", "two"] })),
        ["one", "two"]
    );
    assert_eq!(
        widgets(&json!({
            "items": [
                { "heading": "Per person" },
                { "widget": "one" },
                { "text": "Bots excluded." },
                { "widget": "two" }
            ]
        })),
        ["one", "two"]
    );
}

#[test]
fn a_rename_follows_a_widget_into_the_item_list() {
    let after = renamed(
        json!({
            "title": "Engineering",
            "items": [{ "heading": "Commits" }, { "widget": "old" }]
        }),
        "old",
        "new",
    );

    assert_eq!(
        after,
        json!({
            "title": "Engineering",
            "items": [{ "heading": "Commits" }, { "widget": "new" }]
        })
    );
}

#[test]
fn laying_a_board_out_keeps_its_title_and_drops_the_shorthand() {
    let laid = laid_out(
        json!({ "title": "Engineering", "widgets": ["one", "two"] }),
        &[heading("Per person"), widget("two")],
    )
    .unwrap_or_else(|error| panic!("serialises: {error}"));

    assert_eq!(
        laid,
        json!({
            "title": "Engineering",
            "items": [{ "heading": "Per person" }, { "widget": "two" }]
        })
    );
}

#[test]
fn an_item_naming_two_things_at_once_is_refused() {
    let mixed: Result<Item, _> =
        serde_json::from_value(json!({ "widget": "one", "heading": "Two" }));

    assert!(mixed.is_err(), "{mixed:?}");
}

#[test]
fn a_widget_item_reads_each_size_and_none_when_absent() {
    let cases = [
        (json!({ "widget": "one" }), widget("one")),
        (
            json!({ "widget": "one", "size": "small" }),
            sized("one", WidgetSize::Small),
        ),
        (
            json!({ "widget": "one", "size": "medium" }),
            sized("one", WidgetSize::Medium),
        ),
        (
            json!({ "widget": "one", "size": "large" }),
            sized("one", WidgetSize::Large),
        ),
    ];

    for (raw, expected) in cases {
        let parsed: Item = serde_json::from_value(raw.clone())
            .unwrap_or_else(|error| panic!("should read {raw}: {error}"));
        assert_eq!(
            serde_json::to_value(&parsed).ok(),
            serde_json::to_value(&expected).ok(),
            "should read: {raw}"
        );
    }
}

#[test]
fn a_widget_size_outside_the_three_classes_is_refused_by_name() {
    for raw in [
        json!({ "widget": "one", "size": "huge" }),
        json!({ "widget": "one", "size": "Large" }),
    ] {
        let refused = serde_json::from_value::<Item>(raw.clone())
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();

        assert!(
            refused.contains("`small`, `medium`, `large`"),
            "should refuse {raw} naming the sizes, said: {refused}"
        );
    }
}

#[test]
fn a_widget_size_that_is_not_a_string_is_refused() {
    let read = serde_json::from_value::<Item>(json!({ "widget": "one", "size": 3 }));

    assert!(read.is_err(), "{read:?}");
}

#[test]
fn a_heading_or_text_with_a_size_is_refused() {
    for raw in [
        json!({ "heading": "Commits", "size": "large" }),
        json!({ "text": "Bots excluded.", "size": "small" }),
    ] {
        let refused = serde_json::from_value::<Item>(raw.clone())
            .err()
            .map(|error| error.to_string())
            .unwrap_or_default();

        assert!(
            refused.contains("unknown field `size`"),
            "should refuse {raw}, said: {refused}"
        );
    }
}

#[test]
fn a_stored_body_with_a_bad_size_is_refused_at_its_item() {
    let refused = refusal(&json!({
        "title": "Engineering",
        "items": [{ "heading": "Commits" }, { "widget": "one", "size": "huge" }]
    }));

    assert!(refused.contains("items[1]"), "{refused}");
    assert!(refused.contains("`small`, `medium`, `large`"), "{refused}");

    let on_heading = refusal(&json!({ "items": [{ "heading": "Commits", "size": "small" }] }));
    assert!(on_heading.contains("items[0]"), "{on_heading}");
}

#[test]
fn a_stored_item_keeps_saving_with_a_field_its_kind_does_not_read() {
    for item in [
        json!({ "widget": "one", "note": "x" }),
        json!({ "widget": "one", "note": "x", "size": "large" }),
        json!({ "widget": "one", "width": 2, "sizing": "auto" }),
        json!({ "heading": "Commits", "note": "x" }),
        json!({ "text": "Bots excluded.", "note": "x" }),
    ] {
        let body = json!({ "items": [{ "heading": "Commits" }, item] });

        assert!(check(&body).is_ok(), "should accept: {body}");
    }
}

#[test]
fn an_item_that_names_no_kind_is_refused_at_its_place() {
    let refused = refusal(&json!({ "items": [{ "heading": "Commits" }, { "label": "Commits" }] }));

    assert!(refused.contains("items[1]"), "{refused}");
}

#[test]
fn a_stored_body_with_sizes_or_none_is_accepted() {
    for body in [
        json!({ "items": [{ "widget": "one" }, { "heading": "Commits" }] }),
        json!({ "items": [{ "widget": "one", "size": "small" }, { "widget": "two", "size": "large" }] }),
        json!({ "widgets": ["one"] }),
    ] {
        assert!(check(&body).is_ok(), "should accept: {body}");
    }
}

#[test]
fn laying_a_board_out_keeps_each_size_and_writes_none_for_an_unsized_widget() {
    let laid = laid_out(
        json!({ "title": "Engineering" }),
        &[sized("one", WidgetSize::Large), widget("two")],
    )
    .unwrap_or_else(|error| panic!("serialises: {error}"));

    assert_eq!(
        laid,
        json!({
            "title": "Engineering",
            "items": [{ "widget": "one", "size": "large" }, { "widget": "two" }]
        })
    );
}

#[test]
fn a_rename_keeps_the_size_of_the_renamed_widget() {
    let after = rename_reference(
        json!({ "items": [{ "widget": "old", "size": "small" }] }),
        "old",
        "new",
    );

    assert_eq!(
        after,
        json!({ "items": [{ "widget": "new", "size": "small" }] })
    );
}
