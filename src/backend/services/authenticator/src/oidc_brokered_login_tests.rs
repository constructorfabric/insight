use std::collections::HashMap;
use std::error::Error;
use std::sync::Arc;

use axum::Json;
use axum::extract::{Query, State};
use axum::http::{HeaderMap, StatusCode};
use axum::response::{IntoResponse, Response};
use axum::routing::get;
use base64::Engine as _;
use p256::elliptic_curve::Generate as _;
use p256::pkcs8::{EncodePrivateKey as _, LineEnding};
use uuid::Uuid;

use super::{B64, resolve_target, unverified_jwt_payload};
use crate::config::{LoginSource, LoginSources, ResolveBy};
use crate::identity::{IdentityPersonResolver, IdpIdentity, PersonResolver as _};
use crate::jwt::KeyStore;

type R = Result<(), Box<dyn Error>>;

type Bindings = HashMap<(Uuid, String, String), Uuid>;

const ENTRA_OID: &str = "00000000-0000-4000-8000-0000000000e1";
const GITHUB_ID: &str = "583231";

fn entra_github_and_local_login_of(tenant: Uuid) -> LoginSources {
    let by_alias = HashMap::from([
        (
            "entra".to_owned(),
            LoginSource {
                source_type: "ms-entra".to_owned(),
                external_id_claim: "idp_sub".to_owned(),
            },
        ),
        (
            "github".to_owned(),
            LoginSource {
                source_type: "github".to_owned(),
                external_id_claim: "idp_sub".to_owned(),
            },
        ),
    ]);
    LoginSources {
        brokered_idps: HashMap::from([(tenant, by_alias)]),
        local_login: HashMap::from([(
            tenant,
            LoginSource {
                source_type: "keycloak".to_owned(),
                external_id_claim: "idp_sub".to_owned(),
            },
        )]),
    }
}

#[derive(serde::Deserialize)]
struct ByExternalId {
    source_type: String,
    external_id: String,
}

async fn by_external_id(
    State(bindings): State<Arc<Bindings>>,
    headers: HeaderMap,
    Query(query): Query<ByExternalId>,
) -> Response {
    let token_tenant = headers
        .get(axum::http::header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.strip_prefix("Bearer "))
        .and_then(unverified_jwt_payload)
        .and_then(|claims| claims["tenant_id"].as_str().map(str::to_owned))
        .and_then(|tenant| Uuid::parse_str(&tenant).ok());
    let Some(tenant) = token_tenant else {
        return StatusCode::UNAUTHORIZED.into_response();
    };

    match bindings.get(&(tenant, query.source_type, query.external_id)) {
        Some(person) => Json(serde_json::json!({ "insight_source_id": person })).into_response(),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn identity_holding(bindings: Bindings) -> Result<IdentityPersonResolver, Box<dyn Error>> {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await?;
    let base_url = format!("http://{}", listener.local_addr()?);
    let app = axum::Router::new()
        .route("/internal/persons/by-external-id", get(by_external_id))
        .with_state(Arc::new(bindings));
    tokio::spawn(async move { axum::serve(listener, app).await });

    let pem = p256::SecretKey::generate().to_pkcs8_pem(LineEnding::LF)?;
    let keystore = Arc::new(KeyStore::from_pem_for_test(&pem)?);
    Ok(IdentityPersonResolver::new(
        &base_url,
        keystore,
        "https://gw.example".to_owned(),
        "internal-services".to_owned(),
    )?)
}

fn login(tenant: Uuid, claims: &serde_json::Value) -> anyhow::Result<IdpIdentity> {
    let body = B64.encode(serde_json::to_vec(claims)?);
    let raw = format!("e30.{body}.sig");
    let sub = claims["sub"].as_str().unwrap_or_default();
    Ok(IdpIdentity {
        sub: sub.to_owned(),
        email: String::new(),
        tenant_id: tenant.to_string(),
        resolve_by: resolve_target(
            ResolveBy::ExternalId,
            &raw,
            sub,
            &entra_github_and_local_login_of(tenant),
            "",
        )?,
    })
}

async fn person_of(
    identity: &IdentityPersonResolver,
    tenant: Uuid,
    alias: &str,
    idp_sub: &str,
) -> Result<Option<Uuid>, Box<dyn Error>> {
    let claims = serde_json::json!({ "sub": Uuid::now_v7(), "tenant_id": tenant, "idp_alias": alias, "idp_sub_alias": alias, "idp_sub": idp_sub });
    let resolved = identity.resolve(&login(tenant, &claims)?).await?;
    Ok(resolved
        .map(|resolution| Uuid::parse_str(&resolution.person_id))
        .transpose()?)
}

#[tokio::test]
async fn a_person_bound_to_two_brokered_idps_signs_in_as_one_person_through_each() -> R {
    let (tenant, person) = (Uuid::now_v7(), Uuid::now_v7());
    let identity = identity_holding(HashMap::from([
        (
            (tenant, "ms-entra".to_owned(), ENTRA_OID.to_owned()),
            person,
        ),
        ((tenant, "github".to_owned(), GITHUB_ID.to_owned()), person),
    ]))
    .await?;

    for (alias, idp_sub) in [("entra", ENTRA_OID), ("github", GITHUB_ID)] {
        assert_eq!(
            person_of(&identity, tenant, alias, idp_sub).await?,
            Some(person),
            "a login through {alias} must resolve the bound person"
        );
    }
    Ok(())
}

#[tokio::test]
async fn an_external_id_is_looked_up_only_under_the_source_type_of_its_idp() -> R {
    let (tenant, entra_person) = (Uuid::now_v7(), Uuid::now_v7());
    let identity = identity_holding(HashMap::from([(
        (tenant, "ms-entra".to_owned(), ENTRA_OID.to_owned()),
        entra_person,
    )]))
    .await?;

    assert_eq!(
        person_of(&identity, tenant, "github", ENTRA_OID).await?,
        None,
        "a GitHub login that carries an Entra id must not resolve the Entra person"
    );
    Ok(())
}

#[tokio::test]
async fn the_same_source_and_external_id_in_two_tenants_resolve_the_token_tenants_person() -> R {
    let (tenant_a, person_a) = (Uuid::now_v7(), Uuid::now_v7());
    let (tenant_b, person_b) = (Uuid::now_v7(), Uuid::now_v7());
    let identity = identity_holding(HashMap::from([
        (
            (tenant_a, "github".to_owned(), GITHUB_ID.to_owned()),
            person_a,
        ),
        (
            (tenant_b, "github".to_owned(), GITHUB_ID.to_owned()),
            person_b,
        ),
    ]))
    .await?;

    for (case, tenant, expected) in [
        ("tenant A", tenant_a, Some(person_a)),
        ("tenant B", tenant_b, Some(person_b)),
        ("a tenant with no binding", Uuid::now_v7(), None),
    ] {
        assert_eq!(
            person_of(&identity, tenant, "github", GITHUB_ID).await?,
            expected,
            "wrong person for: {case}"
        );
    }
    Ok(())
}

const ROSTER_ID: &str = "00000000-0000-4000-8000-0000000000a1";

async fn local_person_of(
    identity: &IdentityPersonResolver,
    tenant: Uuid,
    idp_sub: &str,
) -> Result<Option<Uuid>, Box<dyn Error>> {
    let claims =
        serde_json::json!({ "sub": Uuid::now_v7(), "tenant_id": tenant, "idp_sub": idp_sub });
    let resolved = identity.resolve(&login(tenant, &claims)?).await?;
    Ok(resolved
        .map(|resolution| Uuid::parse_str(&resolution.person_id))
        .transpose()?)
}

#[tokio::test]
async fn a_realm_user_and_a_brokered_login_of_one_tenant_each_resolve_under_their_own_source() -> R
{
    let (tenant, realm_person, entra_person) = (Uuid::now_v7(), Uuid::now_v7(), Uuid::now_v7());
    let identity = identity_holding(HashMap::from([
        (
            (tenant, "keycloak".to_owned(), ROSTER_ID.to_owned()),
            realm_person,
        ),
        (
            (tenant, "ms-entra".to_owned(), ENTRA_OID.to_owned()),
            entra_person,
        ),
    ]))
    .await?;

    assert_eq!(
        local_person_of(&identity, tenant, ROSTER_ID).await?,
        Some(realm_person),
        "a realm user must resolve under the local login source"
    );
    assert_eq!(
        person_of(&identity, tenant, "entra", ENTRA_OID).await?,
        Some(entra_person),
        "an Entra login must resolve under the Entra source"
    );
    assert_eq!(
        local_person_of(&identity, tenant, ENTRA_OID).await?,
        None,
        "a realm user that carries an Entra id must not resolve the Entra person"
    );
    Ok(())
}

#[test]
fn a_token_of_tenant_b_never_resolves_through_the_sources_of_tenant_a() {
    let (tenant_a, tenant_b) = (Uuid::now_v7(), Uuid::now_v7());
    let sources_of_a = entra_github_and_local_login_of(tenant_a);

    for (case, claims) in [
        (
            "realm user",
            serde_json::json!({ "sub": "kc-1", "tenant_id": tenant_b, "idp_sub": ROSTER_ID }),
        ),
        (
            "brokered login",
            serde_json::json!({ "sub": "kc-1", "tenant_id": tenant_b, "idp_alias": "entra", "idp_sub_alias": "entra", "idp_sub": ENTRA_OID }),
        ),
        (
            "realm user without a tenant claim",
            serde_json::json!({ "sub": "kc-1", "idp_sub": ROSTER_ID }),
        ),
    ] {
        let body = B64.encode(serde_json::to_vec(&claims).unwrap_or_default());
        let raw = format!("e30.{body}.sig");
        assert!(
            resolve_target(ResolveBy::ExternalId, &raw, "kc-1", &sources_of_a, "").is_err(),
            "should refuse: {case}"
        );
    }
}
