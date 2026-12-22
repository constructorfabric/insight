use std::collections::HashSet;
use std::time::Duration;

use authenticator_sdk::Bearer;
use reqwest::header::AUTHORIZATION;
use serde::Serialize;
use serde::de::DeserializeOwned;
use uuid::Uuid;

use crate::error::IdentityError;
use crate::model::{Me, Person, Profile};
use crate::wire::{
    Cursors, MeResponse, PeoplePage, PersonIds, PersonList, ProfilesRequest, ProfilesResponse,
    RolesResponse, Subchart, VisibleResponse,
};
use crate::{ADMIN_ROLE_ID, MAX_MATCHES, MAX_ROSTER};

const REQUEST_TIMEOUT: Duration = Duration::from_secs(10);

// INVARIANT: above the largest page identity answers (1000 profiles with their attributes).
const MAX_RESPONSE_BYTES: usize = 8 * 1024 * 1024;

const PERSON_IDS_BATCH: usize = 1000;

// INVARIANT: identity refuses a `/v1/people` request with more ids (`MAX_IDS`).
const PEOPLE_IDS_BATCH: usize = 200;

const PEOPLE_PAGE: &str = "500";

const ASSIGNMENTS_PAGE: usize = 500;

const DIRECT_REPORTS_DEPTH: &str = "1";

/// A client of identity-resolution. Each call sends the given bearer verbatim.
#[derive(Debug, Clone)]
pub struct IdentityClient {
    http: reqwest::Client,
    base_url: String,
}

impl IdentityClient {
    /// A client for the service at `base_url`. An empty URL builds an
    /// unconfigured client.
    ///
    /// # Errors
    /// When the HTTP client cannot be built.
    pub fn new(base_url: &str) -> anyhow::Result<Self> {
        Ok(Self {
            http: insight_http_client::client_builder()?
                .timeout(REQUEST_TIMEOUT)
                .redirect(reqwest::redirect::Policy::none())
                .build()?,
            base_url: base_url.trim().trim_end_matches('/').to_owned(),
        })
    }

    #[must_use]
    pub fn is_configured(&self) -> bool {
        !self.base_url.is_empty()
    }

    /// True when the caller of `bearer` holds the admin role, from `/v1/me`.
    ///
    /// # Errors
    /// As [`IdentityError`].
    pub async fn is_admin(&self, bearer: &Bearer) -> Result<bool, IdentityError> {
        let me: RolesResponse = self.get("/v1/me", &[], bearer).await?;

        Ok(me.roles.iter().any(|role| role.role_id == ADMIN_ROLE_ID))
    }

    /// The caller of `bearer`, from `/v1/me`.
    ///
    /// # Errors
    /// As [`IdentityError`].
    pub async fn me(&self, bearer: &Bearer) -> Result<Me, IdentityError> {
        let me: MeResponse = self.get("/v1/me", &[], bearer).await?;
        let is_admin = me.roles.iter().any(|role| role.role_id == ADMIN_ROLE_ID);

        Ok(Me {
            person_id: me.person_id,
            is_admin,
        })
    }

    /// True when `/v1/persons` finds `person` for the caller.
    ///
    /// # Errors
    /// As [`IdentityError`].
    pub async fn knows(&self, bearer: &Bearer, person: Uuid) -> Result<bool, IdentityError> {
        let asked = person.to_string();
        let query = [("q", asked.as_str()), ("limit", "1")];

        let listed: PersonList = self.get("/v1/persons", &query, bearer).await?;

        Ok(listed.items.iter().any(|found| found.person_id == person))
    }

    /// The people of the tenant roster with these ids. Identity omits the
    /// ones the caller cannot see.
    ///
    /// # Errors
    /// As [`IdentityError`].
    pub async fn people(
        &self,
        bearer: &Bearer,
        ids: &[Uuid],
    ) -> Result<Vec<Person>, IdentityError> {
        let mut people = Vec::new();

        for batch in ids.chunks(PEOPLE_IDS_BATCH) {
            let joined = batch
                .iter()
                .map(Uuid::to_string)
                .collect::<Vec<_>>()
                .join(",");
            let limit = batch.len().to_string();
            let query = [
                ("visibility", "tenant"),
                ("ids", joined.as_str()),
                ("limit", limit.as_str()),
            ];

            let page: PeoplePage = self.get("/v1/people", &query, bearer).await?;
            people.extend(page.items);
        }

        Ok(people)
    }

    /// The whole tenant roster, page by page.
    ///
    /// # Errors
    /// [`IdentityError::Truncated`] past [`MAX_ROSTER`] people, on a
    /// repeated cursor or on an empty page with a next cursor; otherwise as
    /// [`IdentityError`].
    pub async fn tenant_roster(&self, bearer: &Bearer) -> Result<Vec<Person>, IdentityError> {
        let mut people = Vec::new();
        let mut cursor: Option<String> = None;
        let mut cursors = Cursors::default();

        loop {
            let mut page = self.roster_page(bearer, &[], cursor.as_deref()).await?;
            if people.len() + page.items.len() > MAX_ROSTER {
                return Err(IdentityError::Truncated);
            }
            let next = cursors.next(&mut page)?;
            people.append(&mut page.items);

            let Some(next) = next else {
                return Ok(people);
            };
            cursor = Some(next);
        }
    }

    /// The ids of the tenant roster that match `needle`, at most
    /// [`MAX_MATCHES`].
    ///
    /// # Errors
    /// [`IdentityError::Truncated`] on a repeated cursor or on an empty page
    /// with a next cursor; otherwise as [`IdentityError`].
    pub async fn people_matching(
        &self,
        bearer: &Bearer,
        needle: &str,
    ) -> Result<Vec<Uuid>, IdentityError> {
        let mut found = Vec::new();
        let mut cursor: Option<String> = None;
        let mut cursors = Cursors::default();

        loop {
            let mut page = self
                .roster_page(bearer, &[("q", needle)], cursor.as_deref())
                .await?;
            let next = cursors.next(&mut page)?;
            found.extend(page.items.into_iter().map(|person| person.person_id));

            cursor = next;
            if cursor.is_none() || found.len() >= MAX_MATCHES {
                break;
            }
        }

        found.truncate(MAX_MATCHES);
        Ok(found)
    }

    /// The subset of `ids` the caller may see, asked in batches.
    ///
    /// # Errors
    /// As [`IdentityError`]. A refusal is an error, never an empty set.
    pub async fn visible(
        &self,
        bearer: &Bearer,
        ids: &[Uuid],
    ) -> Result<HashSet<Uuid>, IdentityError> {
        let mut visible = HashSet::new();

        for batch in ids.chunks(PERSON_IDS_BATCH) {
            let body = PersonIds { person_ids: batch };
            let answered: VisibleResponse = self.post("/v1/visible-persons", &body, bearer).await?;
            visible.extend(answered.visible);
        }

        Ok(visible)
    }

    /// The profiles of `ids` in request order, asked in batches. A blank
    /// `source` is not sent.
    ///
    /// # Errors
    /// As [`IdentityError`].
    pub async fn profiles(
        &self,
        bearer: &Bearer,
        ids: &[Uuid],
        source: Option<&str>,
    ) -> Result<Vec<Profile>, IdentityError> {
        let source = source.map(str::trim).filter(|value| !value.is_empty());
        let mut profiles = Vec::new();

        for batch in ids.chunks(PERSON_IDS_BATCH) {
            let body = ProfilesRequest {
                person_ids: batch,
                source,
            };
            let mut page: ProfilesResponse = self.post("/v1/profiles/batch", &body, bearer).await?;
            profiles.append(&mut page.profiles);
        }

        Ok(profiles)
    }

    /// The direct reports of `person` in the org chart.
    ///
    /// # Errors
    /// As [`IdentityError`].
    pub async fn direct_reports(
        &self,
        bearer: &Bearer,
        person: Uuid,
    ) -> Result<Vec<Uuid>, IdentityError> {
        let path = format!("/v1/subchart/{person}");
        let query = [("depth", DIRECT_REPORTS_DEPTH)];

        let chart: Subchart = self.get(&path, &query, bearer).await?;

        Ok(chart
            .root
            .subordinates
            .into_iter()
            .map(|report| report.person_id)
            .collect())
    }

    /// True when `person` holds an active administrator assignment.
    ///
    /// # Errors
    /// As [`IdentityError`].
    pub async fn holds_admin(&self, bearer: &Bearer, person: Uuid) -> Result<bool, IdentityError> {
        let role = ADMIN_ROLE_ID.to_string();
        let asked = person.to_string();
        let query = [
            ("role", role.as_str()),
            ("person", asked.as_str()),
            ("active", "true"),
        ];

        let listed: PersonList = self.get("/v1/person-roles", &query, bearer).await?;

        Ok(listed
            .items
            .iter()
            .any(|assignment| assignment.person_id == person))
    }

    /// Every active administrator, sorted, each once.
    ///
    /// # Errors
    /// [`IdentityError::Truncated`] on a full page; otherwise as
    /// [`IdentityError`].
    pub async fn admins(&self, bearer: &Bearer) -> Result<Vec<Uuid>, IdentityError> {
        let role = ADMIN_ROLE_ID.to_string();
        let limit = ASSIGNMENTS_PAGE.to_string();
        let query = [
            ("role", role.as_str()),
            ("active", "true"),
            ("limit", limit.as_str()),
        ];

        let listed: PersonList = self.get("/v1/person-roles", &query, bearer).await?;
        if listed.items.len() >= ASSIGNMENTS_PAGE {
            return Err(IdentityError::Truncated);
        }

        let mut people: Vec<Uuid> = listed
            .items
            .into_iter()
            .map(|assignment| assignment.person_id)
            .collect();
        people.sort_unstable();
        people.dedup();

        Ok(people)
    }

    async fn roster_page(
        &self,
        bearer: &Bearer,
        filter: &[(&str, &str)],
        cursor: Option<&str>,
    ) -> Result<PeoplePage, IdentityError> {
        let mut query = vec![("visibility", "tenant"), ("limit", PEOPLE_PAGE)];
        query.extend_from_slice(filter);
        if let Some(cursor) = cursor {
            query.push(("cursor", cursor));
        }

        self.get("/v1/people", &query, bearer).await
    }

    async fn get<T: DeserializeOwned>(
        &self,
        path: &str,
        query: &[(&str, &str)],
        bearer: &Bearer,
    ) -> Result<T, IdentityError> {
        let request = self
            .http
            .get(format!("{}{path}", self.base_url))
            .query(query);

        read(request, bearer).await
    }

    async fn post<T: DeserializeOwned>(
        &self,
        path: &str,
        body: &impl Serialize,
        bearer: &Bearer,
    ) -> Result<T, IdentityError> {
        let request = self
            .http
            .post(format!("{}{path}", self.base_url))
            .json(body);

        read(request, bearer).await
    }
}

async fn read<T: DeserializeOwned>(
    request: reqwest::RequestBuilder,
    bearer: &Bearer,
) -> Result<T, IdentityError> {
    let mut response = request
        .header(AUTHORIZATION, bearer.header_value())
        .send()
        .await?;
    if !response.status().is_success() {
        return Err(IdentityError::Refused(response.status().as_u16()));
    }

    let mut body = Vec::new();
    while let Some(chunk) = response.chunk().await? {
        if chunk.len() > MAX_RESPONSE_BYTES.saturating_sub(body.len()) {
            return Err(IdentityError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }

    Ok(serde_json::from_slice(&body)?)
}
