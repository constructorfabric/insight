pub(crate) mod alert_schedule;
pub(crate) mod alerts;
pub(crate) mod catalog;
pub(crate) mod dataset_tables;
pub(crate) mod datasets;
pub(crate) mod definitions;
pub(crate) mod identity;
pub(crate) mod providers;
pub(crate) mod scoring;
pub(crate) mod scoring_schedule;

fn like_escaped(needle: &str) -> String {
    needle
        .replace('\\', "\\\\")
        .replace('%', "\\%")
        .replace('_', "\\_")
}
