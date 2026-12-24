use serde_json::{Value, json};

use crate::v3::domain::definition::DefinitionId;

pub(super) const ANSWER_TOOL: &str = "answer";
pub(super) const CREATE_TOOL: &str = "create";
pub(super) const LOOK_UP_TOOL: &str = "look_up";
pub(super) const ID_PATTERN: &str = DefinitionId::PATTERN;

pub(super) fn metric_query_schema() -> Value {
    let plain = json!({ "type": "string" });

    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["dataset", "fields", "group_by", "filters"],
        "properties": {
            "dataset": {
                "type": "string",
                "description": "The dataset this metric reads, from the list above.",
            },
            "fields": { "type": "array", "items": metric_field_schema() },
            "time": {
                "type": "object",
                "additionalProperties": false,
                "description": "The dataset field a reader may window and bucket this metric by. Leave it out to use the dataset's own main date.",
                "required": ["field"],
                "properties": { "field": plain },
            },
            "max_range": {
                "type": "string",
                "description": "The widest window this metric will answer, as an ISO duration of whole days, months or years - P30D, P6M, P1Y. A wider request is refused rather than left to time out.",
            },
            "group_by": {
                "type": "array",
                "items": plain,
                "description": "Names this metric produces: the as_name of a field, or `bucket` for a windowed run. Never a dataset field this metric did not select.",
            },
            "order_by": {
                "type": "object",
                "additionalProperties": false,
                "required": ["field"],
                "properties": {
                    "field": {
                        "type": "string",
                        "description": "One as_name this metric produces, an aggregate's own name included.",
                    },
                    "direction": { "enum": ["asc", "desc"] },
                },
            },
            "filters": { "type": "array", "items": condition_schema() },
            "limit": { "type": "integer" },
        },
    })
}

fn condition_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["field", "type", "op", "value"],
        "properties": {
            "field": { "type": "string", "description": "A declared field of the dataset." },
            "type": { "enum": ["string", "int", "float"] },
            "op": { "enum": ["eq", "ne", "gt", "gte", "lt", "lte"] },
            "value": { "type": ["string", "number", "boolean"] },
        },
    })
}

fn metric_field_schema() -> Value {
    let plain = json!({ "type": "string" });
    let field_type = json!({ "enum": ["string", "int", "float"] });

    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["type", "as_name"],
        "properties": {
            "field": {
                "type": "string",
                "description": "The declared field of the dataset this reads. Leave it out only for `count` over the rows.",
            },
            "type": field_type,
            "agg": { "enum": ["count", "sum", "avg", "min", "max"] },
            "as_name": plain,
            "when": {
                "type": "array",
                "description": "Conditions on this aggregate alone, for one half of a rate: a numerator and a denominator that live in the same field are told apart here.",
                "items": condition_schema(),
            },
            "divide": {
                "type": "array",
                "description": "Two as_names of THIS query, [numerator, denominator], both selected before this field. The rate is their division.",
                "items": plain,
            },
            "percent": {
                "type": "boolean",
                "description": "Read that division as a percentage.",
            },
            "exact": {
                "type": "boolean",
                "description": "Show this field's numbers with every digit in the rows behind a widget. Left out, a fraction is rounded to two decimals.",
            },
            "unit": {
                "enum": ["ms", "s", "min", "h", "d"],
                "description": "A number that is a duration: the unit its values are in, so a reader sees 2d 4h rather than the raw number.",
            },
        },
    })
}

fn described(description: &str) -> Value {
    json!({ "type": "string", "description": description })
}

fn proposed_item(body: &Value) -> Value {
    let name =
        described("What a reader calls it, free text. Other items of this create name it by this.");
    let id = json!({
        "type": "string",
        "pattern": ID_PATTERN,
        "description": "The id of a built definition this replaces. Leave it out to create a new one.",
    });

    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["name", "body"],
        "properties": { "id": id, "name": name, "body": body },
    })
}

fn widget_schema() -> Value {
    let plain = json!({ "type": "string" });
    let metric_reference =
        described("The name of the metric in this create, or the id of a built metric.");
    let target = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["value"],
        "description": "A line, bar or area: a level drawn across the chart, in the units a reader sees - on a percentage, 15 is 15%.",
        "properties": { "value": { "type": "number" }, "label": plain },
    });
    let compare = json!({
        "type": "object",
        "additionalProperties": false,
        "description": "A stat: show the change since the period before the picked range.",
        "properties": {
            "better": {
                "enum": ["higher", "lower", "neutral"],
                "description": "Which way is good news. Left out, higher is better.",
            },
        },
    });

    json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["type", "metric"],
        "properties": {
            "type": {
                "enum": [
                    "table", "line", "bar", "area", "stat", "pie", "heatmap", "funnel", "treemap",
                    "scatter",
                ],
            },
            "metric": metric_reference,
            "columns": { "type": "array", "items": plain },
            "x": plain,
            "y": plain,
            "value": plain,
            "label": plain,
            "series": described("A line, area or bar: the column whose values each get their own line, area or bar segment."),
            "horizontal": { "type": "boolean", "description": "A bar: draw the bars across." },
            "stack": {
                "enum": ["percent"],
                "description": "A bar with a series: stack each bar to 100%.",
            },
            "target": target,
            "compare": compare,
            "stages": {
                "type": "array",
                "items": plain,
                "description": "A funnel: 2 to 12 distinct columns of one row, one stage each, in order.",
            },
            "group": described("A treemap: the column that groups its tiles."),
            "size": described("A scatter: the column that sizes each point."),
        },
    })
}

/// WORKAROUND: `strict` is deliberately NOT set. The nested `MetricQuery`
/// shape exceeds the API's compiled-grammar budget and a strict request is
/// refused outright. What the schema cannot enforce, our own validation
/// refuses and the repair round fixes.
pub(super) fn proposal_tools() -> Vec<Value> {
    let widget_reference =
        described("The name of a widget in this create, or the id of a built widget.");
    let metric_query = metric_query_schema();
    let widget = widget_schema();

    let item = json!({
        "type": "object",
        "additionalProperties": false,
        "description": "Exactly one of widget, heading or text.",
        "properties": {
            "widget": widget_reference,
            "heading": { "type": "string" },
            "text": { "type": "string" },
        },
    });
    let dashboard = json!({
        "type": "object",
        "additionalProperties": false,
        "required": ["title", "items"],
        "properties": {
            "title": { "type": "string" },
            "items": { "type": "array", "items": item },
        },
    });

    vec![
        json!({
            "name": LOOK_UP_TOOL,
            "description": "Read what a dataset declares, before writing a metric over it. Call this whenever you do not already know a dataset's exact field names - guessing them is the most common way a metric fails.",
            "input_schema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["datasets"],
                "properties": {
                    "datasets": {
                        "type": "array",
                        "items": { "type": "string" },
                        "description": "Dataset names, at most a handful at a time.",
                    },
                },
            },
        }),
        json!({
            "name": ANSWER_TOOL,
            "description": "Answer a question. Stores nothing. Include the query to read data; leave it out when the question is about what data exists, which the dataset list above already answers.",
            "input_schema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["reply"],
                "properties": { "reply": { "type": "string" }, "query": metric_query.clone() },
            },
        }),
        json!({
            "name": CREATE_TOOL,
            "description": "Build metric, widget and dashboard definitions to store. Use only when asked to build or save something. Carry every definition the request needs: a dashboard request means the metric, the widgets that draw it, and the dashboard holding them.",
            "input_schema": {
                "type": "object",
                "additionalProperties": false,
                "required": ["reply"],
                "properties": {
                    "reply": { "type": "string" },
                    "metric": proposed_item(&metric_query),
                    "widgets": { "type": "array", "items": proposed_item(&widget) },
                    "dashboard": proposed_item(&dashboard),
                },
            },
        }),
    ]
}
