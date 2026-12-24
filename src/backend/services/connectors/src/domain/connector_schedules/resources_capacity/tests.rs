use std::collections::BTreeMap;

use serde_json::json;

use super::*;
use crate::infra::cluster_stub::{Scenario, Stub};

type R = Result<(), Box<dyn std::error::Error>>;

const GIB: u64 = 1 << 30;

fn node(pool: &str, cpu_millis: u64, memory_gib: u64) -> NodeCapacity {
    NodeCapacity {
        allocatable: Request::new(cpu_millis, memory_gib * GIB),
        labels: BTreeMap::from([("pool".to_owned(), pool.to_owned())]),
    }
}

fn placement() -> Result<AirbytePlacement, serde_json::Error> {
    serde_json::from_value(json!({
        "node_selector": {"pool": "jobs"},
        "requests": {
            "orchestrator": {"cpu": "1", "memory": "1Gi"},
            "source": {"cpu": "1", "memory": "1Gi"},
            "destination": {"cpu": "1", "memory": "1Gi"},
            "init": {"cpu": "4", "memory": "4Gi"}
        }
    }))
}

#[test]
fn smaller_values_are_asked_for_only_when_they_can_help() -> R {
    let airbyte = |cpu| Resources {
        airbyte_cpu_millis: Some(cpu),
        ..Resources::default()
    };
    let dbt = |cpu| Resources {
        dbt_cpu_millis: Some(cpu),
        ..Resources::default()
    };
    for (case, sizes, nodes, expected) in [
        ("fits", airbyte(2000), vec![node("jobs", 4000, 4)], Ok(())),
        (
            "larger than the machine",
            airbyte(2001),
            vec![node("jobs", 4000, 4)],
            Err(Refusal::TooLarge("airbyte")),
        ),
        (
            "no machine matches the selector",
            airbyte(1),
            vec![node("general", 64000, 64)],
            Err(Refusal::NoMachine("airbyte")),
        ),
        (
            "the fixed init request is larger than each matching machine",
            airbyte(1),
            vec![node("jobs", 3999, 64), node("general", 64000, 64)],
            Err(Refusal::NoMachine("airbyte")),
        ),
        (
            "dbt does not use the Airbyte selector",
            dbt(1),
            vec![node("general", 4000, 4)],
            Ok(()),
        ),
        (
            "dbt is larger than the machine",
            dbt(4001),
            vec![node("general", 4000, 4)],
            Err(Refusal::TooLarge("dbt")),
        ),
        (
            "no machine at all",
            dbt(1),
            vec![],
            Err(Refusal::NoMachine("dbt")),
        ),
    ] {
        assert_eq!(
            validate_sizes(&sizes, &nodes, &placement()?),
            expected,
            "{case}"
        );
    }
    Ok(())
}

#[test]
fn a_selector_without_a_machine_is_logged_with_the_sync_job() -> R {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()?;
    let mut result: R = Ok(());
    let output = insight_log_context::test_support::capture_output(|| {
        result = runtime.block_on(async {
            let mut stub = Stub::start(Scenario::Accept, "example-tracker", "main").await?;
            stub.cluster.airbyte_placement = placement()?;
            stub.set_nodes(json!([{
                "metadata": {"name": "example-general", "labels": {"pool": "general"}},
                "status": {"allocatable": {"cpu": "64", "memory": "64Gi"}}
            }]))
            .await;
            let instance = Instance::parse("example-tracker", "main")?;
            let patch = serde_json::from_value(json!({"airbyte_cpu_millis": 1}))?;

            let checked = validate(&stub.cluster, &instance, &patch, &Resources::default()).await;

            assert!(
                matches!(
                    checked,
                    Err(Error::UnschedulableResources(Refusal::NoMachine("airbyte")))
                ),
                "{checked:?}"
            );
            Ok(())
        });
    });
    result?;

    let lines: Vec<serde_json::Value> = output
        .lines()
        .map(serde_json::from_str)
        .collect::<Result<_, _>>()?;
    let problems: Vec<_> = lines
        .iter()
        .filter(|line| line["level"] == "WARN")
        .collect();
    assert_eq!(problems.len(), 1, "{output}");
    assert_eq!(
        problems[0]["fields"],
        json!({
            "message": "No node can run the sync pods. The service refused the resource settings.",
            "stage": "airbyte",
            "node_selector": "{\"pool\": \"jobs\"}",
            "connector": "example-tracker",
            "source_id": "main",
        })
    );
    Ok(())
}
