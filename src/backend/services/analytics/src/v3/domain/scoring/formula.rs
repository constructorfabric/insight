use uuid::Uuid;

use super::{Band, Better, Formula, MetricEntry, MetricSource, Pillar};

pub(crate) const FORMULA_VERSION: &str = "2.2";

pub(crate) const IC_ROLE_ID: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00a1);
pub(crate) const MANAGER_ROLE_ID: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00a2);
pub(crate) const IC_FORMULA_ID: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00b1);
pub(crate) const MANAGER_FORMULA_ID: Uuid =
    Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00b2);
pub(crate) const SEED_RULE_ID: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00c1);

pub(crate) const DELIVERY_PILLAR_ID: Uuid =
    Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00d1);
pub(crate) const QUALITY_PILLAR_ID: Uuid =
    Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00d2);
pub(crate) const ENGAGEMENT_PILLAR_ID: Uuid =
    Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_00d3);

const METRIC_CLOSED: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0101);
const METRIC_BUGS: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0102);
const METRIC_MERGED: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0103);
const METRIC_MERGE_RATE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0201);
const METRIC_STALE: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0202);
const METRIC_REOPENED: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0203);
const METRIC_REVIEWS: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0301);
const METRIC_COMMENTS: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0302);
const METRIC_LOGGED: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0303);
const METRIC_AI_DAYS: Uuid = Uuid::from_u128(0x0000_0000_0000_4000_8000_0000_0000_0304);

pub(crate) fn default_formula() -> Formula {
    document(IC_FORMULA_ID)
}

pub(crate) fn manager_formula() -> Formula {
    document(MANAGER_FORMULA_ID)
}

fn document(id: Uuid) -> Formula {
    Formula {
        id: id.to_string(),
        version: FORMULA_VERSION.to_owned(),
        show_ranks: true,
        bands: vec![
            band("Building", 0, 29),
            band("Developing", 30, 49),
            band("Solid", 50, 69),
            band("Strong", 70, 100),
        ],
        pillars: vec![delivery(), quality(), engagement()],
    }
}

fn delivery() -> Pillar {
    Pillar {
        id: DELIVERY_PILLAR_ID.to_string(),
        name: "Delivery".to_owned(),
        weight: 34,
        metrics: vec![
            metric(
                METRIC_CLOSED,
                "Tasks closed",
                "tasks.closed_task",
                Better::More,
                34,
                "tasks",
            ),
            metric(
                METRIC_BUGS,
                "Bugs closed",
                "tasks.bugs_fixed",
                Better::More,
                33,
                "bugs",
            ),
            metric(
                METRIC_MERGED,
                "PRs merged",
                "git.default_branch_prs_merged",
                Better::More,
                33,
                "PRs",
            ),
        ],
    }
}

fn quality() -> Pillar {
    Pillar {
        id: QUALITY_PILLAR_ID.to_string(),
        name: "Quality".to_owned(),
        weight: 33,
        metrics: vec![
            metric(
                METRIC_MERGE_RATE,
                "PR merge rate",
                "git.default_branch_merge_rate",
                Better::More,
                25,
                "%",
            ),
            metric(
                METRIC_STALE,
                "Stale in progress",
                "tasks.stale_in_progress",
                Better::Less,
                25,
                "tasks",
            ),
            metric(
                METRIC_REOPENED,
                "Tasks reopened",
                "tasks.reopen_rate",
                Better::Less,
                50,
                "%",
            ),
        ],
    }
}

fn engagement() -> Pillar {
    Pillar {
        id: ENGAGEMENT_PILLAR_ID.to_string(),
        name: "Engagement".to_owned(),
        weight: 33,
        metrics: vec![
            metric(
                METRIC_REVIEWS,
                "Reviews performed",
                "git.reviews_performed",
                Better::More,
                40,
                "reviews",
            ),
            metric(
                METRIC_COMMENTS,
                "Comments on others",
                "git.pr_comments_on_others",
                Better::More,
                50,
                "comments",
            ),
            metric(
                METRIC_LOGGED,
                "Logged time",
                "tasks.logged_hours",
                Better::More,
                5,
                "h",
            ),
            metric(
                METRIC_AI_DAYS,
                "AI active days",
                "ai.active_days",
                Better::More,
                5,
                "days",
            ),
        ],
    }
}

fn band(name: &str, from: u8, to: u8) -> Band {
    Band {
        name: name.to_owned(),
        from,
        to,
    }
}

fn metric(
    id: Uuid,
    label: &str,
    metric_key: &str,
    better: Better,
    weight: u16,
    unit: &str,
) -> MetricEntry {
    MetricEntry {
        id: id.to_string(),
        label: label.to_owned(),
        unit: Some(unit.to_owned()),
        weight,
        better,
        no_value: None,
        source: MetricSource::Builtin {
            metric_key: metric_key.to_owned(),
        },
    }
}
