#![expect(
    clippy::missing_errors_doc,
    reason = "lib.rs only serves this crate's binary and tests; service and tool crates carry no doc comments"
)]

mod emit;
mod real_ip;
pub mod schema;
mod validate;

pub use emit::Settings;
pub use real_ip::parse_set_real_ip_from;
pub use schema::RouteConfig;
pub use validate::ValidationErrors;

pub fn generate(yaml: &str, settings: &Settings) -> anyhow::Result<String> {
    let config = RouteConfig::parse(yaml).map_err(|e| anyhow::anyhow!("parse routes.yaml: {e}"))?;
    validate::validate(&config)?;
    for cidr in &settings.set_real_ip_from {
        parse_set_real_ip_from(cidr).map_err(|e| anyhow::anyhow!("set_real_ip_from: {e}"))?;
    }
    emit::emit(&config, settings)
}
