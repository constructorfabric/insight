use chrono::{DateTime, Utc};
use sea_orm::sea_query::Condition;
use sea_orm::{
    ActiveValue::Set, ColumnTrait as _, ConnectionTrait, DbErr, EntityTrait as _, Order,
    QueryFilter as _, QueryOrder as _, QuerySelect as _,
};
use uuid::Uuid;

use super::entity::api_tokens;
use super::scope::TokenScopes;
use super::{Owner, PageCursor, TokenHash, TokenHolder, TokenLabel};

#[derive(Debug)]
pub(crate) struct NewToken<'a> {
    pub(crate) token_id: Uuid,
    pub(crate) owner: Owner,
    pub(crate) label: &'a TokenLabel,
    pub(crate) hint: &'a str,
    pub(crate) scopes: &'a TokenScopes,
    pub(crate) hash: &'a TokenHash,
    pub(crate) created_at: DateTime<Utc>,
    pub(crate) expires_at: DateTime<Utc>,
}

#[derive(Debug, Clone, Copy)]
pub(crate) struct Page {
    pub(crate) after: Option<PageCursor>,
    pub(crate) limit: u64,
}

#[derive(Debug)]
pub(crate) struct StoredToken {
    pub(crate) holder: TokenHolder,
    pub(crate) hash: Vec<u8>,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Revoked {
    Deleted,
    NotFound,
}

fn owned_by(owner: Owner) -> Condition {
    Condition::all()
        .add(api_tokens::Column::InsightTenantId.eq(owner.tenant_id))
        .add(api_tokens::Column::PersonId.eq(owner.person_id))
}

fn active_at(now: DateTime<Utc>) -> Condition {
    Condition::all().add(api_tokens::Column::ExpiresAt.gt(now))
}

pub(crate) async fn insert(db: &impl ConnectionTrait, token: NewToken<'_>) -> Result<(), DbErr> {
    api_tokens::Entity::insert(api_tokens::ActiveModel {
        id: Set(token.token_id),
        insight_tenant_id: Set(token.owner.tenant_id),
        token_hash: Set(token.hash.as_bytes().to_vec()),
        person_id: Set(token.owner.person_id),
        label: Set(token.label.as_str().to_owned()),
        hint: Set(token.hint.to_owned()),
        scopes: Set(token.scopes.to_column()),
        created_by: Set(token.owner.person_id),
        created_at: Set(token.created_at),
        expires_at: Set(token.expires_at),
    })
    .exec(db)
    .await?;
    Ok(())
}

pub(crate) async fn list(
    db: &impl ConnectionTrait,
    owner: Owner,
    page: Page,
) -> Result<(Vec<api_tokens::Model>, Option<PageCursor>), DbErr> {
    let limit = page.limit;

    let mut query = api_tokens::Entity::find().filter(owned_by(owner));
    if let Some(after) = page.after {
        query = query.filter(
            Condition::any()
                .add(api_tokens::Column::CreatedAt.lt(after.created_at))
                .add(
                    Condition::all()
                        .add(api_tokens::Column::CreatedAt.eq(after.created_at))
                        .add(api_tokens::Column::Id.lt(after.id)),
                ),
        );
    }

    let mut rows = query
        .order_by(api_tokens::Column::CreatedAt, Order::Desc)
        .order_by(api_tokens::Column::Id, Order::Desc)
        .limit(limit + 1)
        .all(db)
        .await?;

    let has_more = u64::try_from(rows.len()).unwrap_or(u64::MAX) > limit;
    rows.truncate(usize::try_from(limit).unwrap_or(usize::MAX));
    let next = has_more
        .then(|| rows.last())
        .flatten()
        .map(|row| PageCursor {
            created_at: row.created_at,
            id: row.id,
        });
    Ok((rows, next))
}

pub(crate) async fn get(
    db: &impl ConnectionTrait,
    owner: Owner,
    token_id: Uuid,
) -> Result<Option<api_tokens::Model>, DbErr> {
    api_tokens::Entity::find()
        .filter(owned_by(owner))
        .filter(api_tokens::Column::Id.eq(token_id))
        .one(db)
        .await
}

pub(crate) async fn revoke(
    db: &impl ConnectionTrait,
    owner: Owner,
    token_id: Uuid,
) -> Result<Revoked, DbErr> {
    let deleted = api_tokens::Entity::delete_many()
        .filter(owned_by(owner))
        .filter(api_tokens::Column::Id.eq(token_id))
        .exec(db)
        .await?;

    Ok(match deleted.rows_affected {
        0 => Revoked::NotFound,
        _ => Revoked::Deleted,
    })
}

pub(crate) async fn holder(
    db: &impl ConnectionTrait,
    token_id: Uuid,
    at: DateTime<Utc>,
) -> Result<Option<StoredToken>, DbErr> {
    let row = api_tokens::Entity::find_by_id(token_id)
        .filter(active_at(at))
        .one(db)
        .await?;

    Ok(row
        .filter(|row| row.expires_at > at)
        .map(|row| StoredToken {
            holder: TokenHolder {
                token_id: row.id,
                tenant_id: row.insight_tenant_id,
                person_id: row.person_id,
                label: TokenLabel(row.label),
                scopes: TokenScopes::from_column(&row.scopes),
                expires_at: row.expires_at,
            },
            hash: row.token_hash,
        }))
}
