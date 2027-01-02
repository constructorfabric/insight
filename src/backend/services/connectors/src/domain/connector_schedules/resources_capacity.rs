use super::{Error, Instance, Resources, resources::ResourcePatch};
use crate::infra::cluster::{
    Cluster,
    capacity::{AirbytePlacement, NodeCapacity, Request},
};

const SMALLEST: Option<u64> = Some(1);

#[derive(Debug, PartialEq, Eq, thiserror::Error)]
pub(crate) enum Refusal {
    #[error("No available machine can fit this. Enter smaller values.")]
    TooLarge(&'static str),
    #[error("No available machine can run this with any values. Ask your operator.")]
    NoMachine(&'static str),
}

pub(super) async fn validate(
    cluster: &Cluster,
    instance: &Instance,
    patch: &ResourcePatch,
    stored: &Resources,
) -> Result<(), Error> {
    if !patch.sets_pod_resources() || !cluster.enabled() {
        return Ok(());
    }

    let nodes = match cluster.node_capacity().await {
        Ok(nodes) => nodes,
        Err(error) => {
            tracing::warn!(
                %error,
                connector = instance.connector.as_str(),
                source_id = instance.source_id.as_str(),
                "Node capacity read failed. Use resource range validation."
            );
            return Ok(());
        }
    };

    let checked = validate_sizes(&patch.merge(stored), &nodes, &cluster.airbyte_placement);
    if let Err(Refusal::NoMachine(stage)) = &checked {
        tracing::warn!(
            stage,
            node_selector = ?cluster.airbyte_placement.node_selector,
            connector = instance.connector.as_str(),
            source_id = instance.source_id.as_str(),
            "No node can run the sync pods. The service refused the resource settings."
        );
    }
    checked.map_err(Error::UnschedulableResources)
}

fn validate_sizes(
    sizes: &Resources,
    nodes: &[NodeCapacity],
    airbyte: &AirbytePlacement,
) -> Result<(), Refusal> {
    let airbyte_nodes: Vec<_> = nodes
        .iter()
        .filter(|node| {
            airbyte
                .node_selector
                .iter()
                .all(|(key, value)| node.labels.get(key) == Some(value))
        })
        .map(|node| node.allocatable)
        .collect();
    let general_nodes: Vec<_> = nodes.iter().map(|node| node.allocatable).collect();

    validate_stage(
        "airbyte",
        sizes.airbyte_cpu_millis,
        sizes.airbyte_memory_bytes,
        &airbyte_nodes,
        |cpu, memory| {
            airbyte
                .request(cpu, memory)
                .unwrap_or_else(|| container(cpu, memory))
        },
    )?;
    validate_stage(
        "dbt",
        sizes.dbt_cpu_millis,
        sizes.dbt_memory_bytes,
        &general_nodes,
        container,
    )?;
    validate_stage(
        "identity",
        sizes.identity_cpu_millis,
        sizes.identity_memory_bytes,
        &general_nodes,
        container,
    )
}

fn validate_stage(
    stage: &'static str,
    cpu: Option<u32>,
    memory: Option<u64>,
    nodes: &[Request],
    pod: impl Fn(Option<u64>, Option<u64>) -> Request,
) -> Result<(), Refusal> {
    if cpu.is_none() && memory.is_none() {
        return Ok(());
    }
    if cannot_fit(pod(SMALLEST, SMALLEST), nodes) {
        return Err(Refusal::NoMachine(stage));
    }
    if cannot_fit(pod(cpu.map(u64::from), memory), nodes) {
        return Err(Refusal::TooLarge(stage));
    }
    Ok(())
}

fn container(cpu: Option<u64>, memory: Option<u64>) -> Request {
    Request::new(cpu.unwrap_or(0), memory.unwrap_or(0))
}

fn cannot_fit(request: Request, nodes: &[Request]) -> bool {
    !nodes.iter().any(|node| request.fits(*node))
}

#[cfg(test)]
mod tests;
