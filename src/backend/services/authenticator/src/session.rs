use std::collections::HashMap;

use anyhow::Context as _;
use redis::AsyncCommands;
use redis::aio::ConnectionManager;

const REDACTED: &str = "<redacted>";

#[derive(Clone)]
pub struct LoginState {
    pub pkce_verifier: String,
    pub nonce: String,
    pub return_to: String,
    pub issuer: String,
    pub override_email: String,
}

impl std::fmt::Debug for LoginState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LoginState")
            .field("pkce_verifier", &REDACTED)
            .field("nonce", &REDACTED)
            .field("return_to", &self.return_to)
            .field("issuer", &self.issuer)
            .field("override_email", &REDACTED)
            .finish()
    }
}

impl LoginState {
    fn to_fields(&self) -> Vec<(&'static str, String)> {
        vec![
            ("pkce_verifier", self.pkce_verifier.clone()),
            ("nonce", self.nonce.clone()),
            ("return_to", self.return_to.clone()),
            ("issuer", self.issuer.clone()),
            ("override_email", self.override_email.clone()),
        ]
    }

    fn from_map(map: &HashMap<String, String>) -> Self {
        let get = |k: &str| map.get(k).cloned().unwrap_or_default();
        Self {
            pkce_verifier: get("pkce_verifier"),
            nonce: get("nonce"),
            return_to: get("return_to"),
            issuer: get("issuer"),
            override_email: get("override_email"),
        }
    }
}

#[derive(Clone)]
pub struct SessionRecord {
    pub person_id: String,
    pub email: String,
    pub tenant_id: String,
    pub roles: Vec<String>,
    pub idp_iss: String,
    pub idp_sub: String,
    pub idp_sid: Option<String>,
    pub id_token: String,
    pub idp_refresh_token: Option<String>,
    pub idp_access_expires_at: Option<u64>,
    pub created_at: u64,
    pub expires_at: u64,
    pub absolute_expires_at: u64,
    pub user_agent: String,
    pub ip: String,
    pub csrf_token: String,
    pub current_token: String,
    pub impersonator_person_id: String,
    pub impersonator_email: String,
}

impl std::fmt::Debug for SessionRecord {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionRecord")
            .field("person_id", &self.person_id)
            .field("email", &REDACTED)
            .field("tenant_id", &self.tenant_id)
            .field("roles", &self.roles)
            .field("idp_iss", &self.idp_iss)
            .field("idp_sub", &self.idp_sub)
            .field("idp_sid", &self.idp_sid)
            .field("id_token", &REDACTED)
            .field(
                "idp_refresh_token",
                &self.idp_refresh_token.as_ref().map(|_| REDACTED),
            )
            .field("idp_access_expires_at", &self.idp_access_expires_at)
            .field("created_at", &self.created_at)
            .field("expires_at", &self.expires_at)
            .field("absolute_expires_at", &self.absolute_expires_at)
            .field("user_agent", &REDACTED)
            .field("ip", &REDACTED)
            .field("csrf_token", &REDACTED)
            .field("current_token", &REDACTED)
            .field("impersonator_person_id", &self.impersonator_person_id)
            .field("impersonator_email", &REDACTED)
            .finish()
    }
}

impl SessionRecord {
    fn to_fields(&self) -> Vec<(&'static str, String)> {
        let json = |v: &[String]| serde_json::to_string(v).unwrap_or_else(|_| "[]".to_owned());
        vec![
            ("person_id", self.person_id.clone()),
            ("email", self.email.clone()),
            ("tenant_id", self.tenant_id.clone()),
            ("roles", json(&self.roles)),
            ("idp_iss", self.idp_iss.clone()),
            ("idp_sub", self.idp_sub.clone()),
            ("idp_sid", self.idp_sid.clone().unwrap_or_default()),
            ("id_token", self.id_token.clone()),
            (
                "idp_refresh_token",
                self.idp_refresh_token.clone().unwrap_or_default(),
            ),
            (
                "idp_access_expires_at",
                self.idp_access_expires_at
                    .map(|v| v.to_string())
                    .unwrap_or_default(),
            ),
            ("created_at", self.created_at.to_string()),
            ("expires_at", self.expires_at.to_string()),
            ("absolute_expires_at", self.absolute_expires_at.to_string()),
            ("user_agent", self.user_agent.clone()),
            ("ip", self.ip.clone()),
            ("csrf_token", self.csrf_token.clone()),
            ("current_token", self.current_token.clone()),
            (
                "impersonator_person_id",
                self.impersonator_person_id.clone(),
            ),
            ("impersonator_email", self.impersonator_email.clone()),
        ]
    }

    fn from_map(map: &HashMap<String, String>) -> Self {
        let get = |k: &str| map.get(k).cloned().unwrap_or_default();
        let opt = |k: &str| {
            let v = get(k);
            if v.is_empty() { None } else { Some(v) }
        };
        let parse_vec = |k: &str| serde_json::from_str::<Vec<String>>(&get(k)).unwrap_or_default();
        let parse_u64 = |k: &str| get(k).parse::<u64>().unwrap_or(0);

        Self {
            person_id: get("person_id"),
            email: get("email"),
            tenant_id: get("tenant_id"),
            roles: parse_vec("roles"),
            idp_iss: get("idp_iss"),
            idp_sub: get("idp_sub"),
            idp_sid: opt("idp_sid"),
            id_token: get("id_token"),
            idp_refresh_token: opt("idp_refresh_token"),
            idp_access_expires_at: opt("idp_access_expires_at").and_then(|v| v.parse().ok()),
            created_at: parse_u64("created_at"),
            expires_at: parse_u64("expires_at"),
            absolute_expires_at: parse_u64("absolute_expires_at"),
            user_agent: get("user_agent"),
            ip: get("ip"),
            csrf_token: get("csrf_token"),
            current_token: get("current_token"),
            impersonator_person_id: get("impersonator_person_id"),
            impersonator_email: get("impersonator_email"),
        }
    }
}

pub struct NewSession {
    pub session_id: String,
    pub token: String,
    pub record: SessionRecord,
    pub jwt: String,
    pub jwt_reissue_after_seconds: u64,
    pub refresh_due_at: Option<u64>,
}

fn session_key(session_id: &str) -> String {
    format!("{{asm}}:session:{session_id}")
}
fn token_key(token: &str) -> String {
    format!("{{asm}}:token:{token}")
}
fn jwt_key(session_id: &str) -> String {
    format!("{{asm}}:jwt:{session_id}")
}
fn user_sessions_key(tenant_id: &str, person_id: &str) -> String {
    format!("{{asm}}:user_sessions:{tenant_id}:{person_id}")
}
fn sid_index_key(iss: &str, idp_sid: &str) -> String {
    format!("{{asm}}:sid_index:{iss}:{idp_sid}")
}
fn sub_index_key(iss: &str, idp_sub: &str) -> String {
    format!("{{asm}}:sub_index:{iss}:{idp_sub}")
}
fn logout_jti_key(iss: &str, jti: &str) -> String {
    format!("{{asm}}:logout_jti:{iss}:{jti}")
}
fn login_state_key(state: &str) -> String {
    format!("{{asm}}:login_state:{state}")
}
const LOGIN_STATE_LIVE_KEY: &str = "{asm}:login_state_live";
fn service_jti_key(service: &str, jti: &str) -> String {
    format!("{{asm}}:svc_jti:{service}:{jti}")
}
const REFRESH_DUE_KEY: &str = "{asm}:idp_refresh_due";

#[derive(Clone)]
pub struct SessionManager {
    conn: ConnectionManager,
}

impl SessionManager {
    pub async fn connect(redis_url: &str) -> anyhow::Result<Self> {
        anyhow::ensure!(!redis_url.is_empty(), "redis_url is required (fail closed)");
        let client = redis::Client::open(redis_url).context("open Redis client")?;
        let mut conn = client
            .get_connection_manager()
            .await
            .context("establish Redis connection manager")?;

        let info: String = redis::cmd("INFO")
            .arg("server")
            .query_async(&mut conn)
            .await
            .context("read Redis server info")?;
        let version = info
            .lines()
            .find_map(|l| l.strip_prefix("redis_version:"))
            .map_or("", str::trim);
        let major: u64 = version
            .split('.')
            .next()
            .and_then(|v| v.parse().ok())
            .unwrap_or(0);
        anyhow::ensure!(
            major >= 7,
            "Redis >= 7.0 required (EXPIREAT NX/GT), server reports {version:?}"
        );

        Ok(Self { conn })
    }

    pub async fn ping(&self) -> anyhow::Result<()> {
        let mut conn = self.conn.clone();
        let pong: String = redis::cmd("PING")
            .query_async(&mut conn)
            .await
            .context("Redis PING")?;
        anyhow::ensure!(pong == "PONG", "unexpected PING reply: {pong}");
        Ok(())
    }

    pub async fn put_login_state(
        &self,
        state: &str,
        ls: &LoginState,
        ttl_seconds: u64,
        now: u64,
    ) -> anyhow::Result<()> {
        let mut conn = self.conn.clone();
        let key = login_state_key(state);
        redis::pipe()
            .atomic()
            .hset_multiple(&key, &ls.to_fields())
            .ignore()
            .expire(&key, i64::try_from(ttl_seconds).unwrap_or(300))
            .ignore()
            .zadd(
                LOGIN_STATE_LIVE_KEY,
                state,
                i64::try_from(now + ttl_seconds).unwrap_or(i64::MAX),
            )
            .ignore()
            .query_async::<()>(&mut conn)
            .await
            .context("store login state")?;
        Ok(())
    }

    pub async fn live_login_states(&self, now: u64) -> anyhow::Result<u64> {
        let mut conn = self.conn.clone();
        conn.zcount(LOGIN_STATE_LIVE_KEY, format!("({now}"), "+inf")
            .await
            .context("count live login states")
    }

    pub async fn rate_limit_take(
        &self,
        class: &str,
        key: &str,
        spec: crate::ratelimit::BucketSpec,
        now: u64,
    ) -> anyhow::Result<bool> {
        crate::ratelimit::take(&self.conn, class, key, spec, now).await
    }

    pub async fn take_login_state(&self, state: &str) -> anyhow::Result<Option<LoginState>> {
        let mut conn = self.conn.clone();
        let key = login_state_key(state);
        let (map, _deleted, _unindexed): (HashMap<String, String>, i64, i64) = redis::pipe()
            .atomic()
            .hgetall(&key)
            .del(&key)
            .zrem(LOGIN_STATE_LIVE_KEY, state)
            .query_async(&mut conn)
            .await
            .context("take login state")?;
        if map.is_empty() {
            return Ok(None);
        }
        Ok(Some(LoginState::from_map(&map)))
    }

    pub async fn guard_service_jti(
        &self,
        service: &str,
        jti: &str,
        ttl_seconds: u64,
    ) -> anyhow::Result<bool> {
        let mut conn = self.conn.clone();
        let set: Option<String> = redis::cmd("SET")
            .arg(service_jti_key(service, jti))
            .arg("1")
            .arg("NX")
            .arg("EX")
            .arg(ttl_seconds.max(1))
            .query_async(&mut conn)
            .await
            .context("guard service-token jti (NX EX)")?;
        Ok(set.is_some())
    }

    pub async fn create_session(&self, s: &NewSession) -> anyhow::Result<()> {
        let mut conn = self.conn.clone();
        let r = &s.record;
        let skey = session_key(&s.session_id);
        let expires_at = i64::try_from(r.expires_at).unwrap_or(i64::MAX);

        let fields = r.to_fields();

        let mut pipe = redis::pipe();
        pipe.atomic();
        pipe.hset_multiple(&skey, &fields).ignore();
        pipe.expire_at(&skey, expires_at).ignore();
        pipe.set(token_key(&s.token), &s.session_id).ignore();
        pipe.expire_at(token_key(&s.token), expires_at).ignore();
        pipe.set_options(
            jwt_key(&s.session_id),
            &s.jwt,
            redis::SetOptions::default()
                .with_expiration(redis::SetExpiry::EX(s.jwt_reissue_after_seconds)),
        )
        .ignore();
        let ukey = user_sessions_key(&r.tenant_id, &r.person_id);
        let created = i64::try_from(r.created_at).unwrap_or(0);
        let absolute = i64::try_from(r.absolute_expires_at).unwrap_or(i64::MAX);
        pipe.zrembyscore(&ukey, 0, created).ignore();
        pipe.zadd(&ukey, &s.session_id, expires_at).ignore();
        // EXPIREAT GT treats a key without a TTL as infinite, so NX seeds one first.
        pipe.cmd("EXPIREAT")
            .arg(&ukey)
            .arg(absolute)
            .arg("NX")
            .ignore();
        pipe.cmd("EXPIREAT")
            .arg(&ukey)
            .arg(absolute)
            .arg("GT")
            .ignore();
        if !r.impersonator_person_id.is_empty() {
            let ikey = user_sessions_key(&r.tenant_id, &r.impersonator_person_id);
            pipe.zrembyscore(&ikey, 0, created).ignore();
            pipe.zadd(&ikey, &s.session_id, absolute).ignore();
            pipe.cmd("EXPIREAT")
                .arg(&ikey)
                .arg(absolute)
                .arg("NX")
                .ignore();
            pipe.cmd("EXPIREAT")
                .arg(&ikey)
                .arg(absolute)
                .arg("GT")
                .ignore();
        }
        if let Some(sid) = &r.idp_sid {
            let idx = sid_index_key(&r.idp_iss, sid);
            pipe.sadd(&idx, &s.session_id).ignore();
            pipe.cmd("EXPIREAT")
                .arg(&idx)
                .arg(absolute)
                .arg("NX")
                .ignore();
            pipe.cmd("EXPIREAT")
                .arg(&idx)
                .arg(absolute)
                .arg("GT")
                .ignore();
        }
        if !r.idp_sub.is_empty() {
            let idx = sub_index_key(&r.idp_iss, &r.idp_sub);
            pipe.sadd(&idx, &s.session_id).ignore();
            pipe.cmd("EXPIREAT")
                .arg(&idx)
                .arg(absolute)
                .arg("NX")
                .ignore();
            pipe.cmd("EXPIREAT")
                .arg(&idx)
                .arg(absolute)
                .arg("GT")
                .ignore();
        }
        if let Some(due) = s.refresh_due_at {
            pipe.zadd(
                REFRESH_DUE_KEY,
                &s.session_id,
                i64::try_from(due).unwrap_or(i64::MAX),
            )
            .ignore();
        }

        pipe.query_async::<()>(&mut conn)
            .await
            .context("create session pipeline")?;
        Ok(())
    }

    pub async fn resolve_by_token(
        &self,
        token: &str,
    ) -> anyhow::Result<Option<(String, SessionRecord)>> {
        let mut conn = self.conn.clone();
        let session_id: Option<String> = conn
            .get(token_key(token))
            .await
            .context("resolve token mapping")?;
        let Some(session_id) = session_id else {
            return Ok(None);
        };
        match self.load_session(&session_id).await? {
            Some(record) => Ok(Some((session_id, record))),
            None => Ok(None),
        }
    }

    pub async fn load_session(&self, session_id: &str) -> anyhow::Result<Option<SessionRecord>> {
        let mut conn = self.conn.clone();
        let map: HashMap<String, String> = conn
            .hgetall(session_key(session_id))
            .await
            .context("load session hash")?;
        if map.is_empty() {
            return Ok(None);
        }
        Ok(Some(SessionRecord::from_map(&map)))
    }

    pub async fn get_linked_jwt(&self, session_id: &str) -> anyhow::Result<Option<String>> {
        let mut conn = self.conn.clone();
        conn.get(jwt_key(session_id))
            .await
            .context("read linked JWT")
    }

    pub async fn store_reissued_jwt(
        &self,
        session_id: &str,
        jwt: &str,
        ttl_seconds: u64,
    ) -> anyhow::Result<bool> {
        let mut conn = self.conn.clone();
        let set: Option<String> = redis::cmd("SET")
            .arg(jwt_key(session_id))
            .arg(jwt)
            .arg("NX")
            .arg("EX")
            .arg(ttl_seconds)
            .query_async(&mut conn)
            .await
            .context("store reissued JWT (NX EX)")?;
        Ok(set.is_some())
    }

    pub async fn rotate_session(
        &self,
        session_id: &str,
        record: &SessionRecord,
        presented_token: &str,
        new_token: &str,
        new_expires_at: u64,
        grace_ms: u64,
    ) -> anyhow::Result<bool> {
        const ROTATE_LUA: &str = r"
            if redis.call('HGET', KEYS[1], 'current_token') ~= ARGV[1] then return 0 end
            redis.call('SET', KEYS[2], ARGV[2])
            redis.call('EXPIREAT', KEYS[2], ARGV[3])
            redis.call('PEXPIRE', KEYS[3], ARGV[4])
            redis.call('HSET', KEYS[1], 'expires_at', ARGV[3], 'current_token', ARGV[5])
            redis.call('EXPIREAT', KEYS[1], ARGV[3])
            redis.call('ZADD', KEYS[4], ARGV[3], ARGV[2])
            return 1
        ";
        let mut conn = self.conn.clone();
        let expires_at = i64::try_from(new_expires_at).unwrap_or(i64::MAX);
        let rotated: i64 = redis::Script::new(ROTATE_LUA)
            .key(session_key(session_id))
            .key(token_key(new_token))
            .key(token_key(&record.current_token))
            .key(user_sessions_key(&record.tenant_id, &record.person_id))
            .arg(presented_token)
            .arg(session_id)
            .arg(expires_at)
            .arg(i64::try_from(grace_ms).unwrap_or(250))
            .arg(new_token)
            .invoke_async(&mut conn)
            .await
            .context("rotate session (CAS)")?;
        Ok(rotated == 1)
    }

    pub async fn update_session_roles(
        &self,
        session_id: &str,
        roles: &[String],
    ) -> anyhow::Result<()> {
        const STORE_LUA: &str = r"
            if redis.call('EXISTS', KEYS[1]) == 0 then return 0 end
            redis.call('HSET', KEYS[1], 'roles', ARGV[1])
            return 1
        ";
        let json = serde_json::to_string(roles).context("serialize session roles")?;
        let mut conn = self.conn.clone();
        let _: i64 = redis::Script::new(STORE_LUA)
            .key(session_key(session_id))
            .arg(json)
            .invoke_async(&mut conn)
            .await
            .context("store session roles (guarded)")?;
        Ok(())
    }

    pub async fn try_lead(&self, key: &str, holder: &str, ttl_ms: u64) -> anyhow::Result<bool> {
        const LEAD_LUA: &str = r"
            if redis.call('SET', KEYS[1], ARGV[1], 'NX', 'PX', ARGV[2]) then return 1 end
            if redis.call('GET', KEYS[1]) == ARGV[1] then
                redis.call('PEXPIRE', KEYS[1], ARGV[2])
                return 1
            end
            return 0
        ";
        let mut conn = self.conn.clone();
        let led: i64 = redis::Script::new(LEAD_LUA)
            .key(key)
            .arg(holder)
            .arg(ttl_ms.max(1))
            .invoke_async(&mut conn)
            .await
            .context("acquire/renew leader lock")?;
        Ok(led == 1)
    }

    pub async fn due_refresh_sessions(
        &self,
        now: u64,
        limit: usize,
    ) -> anyhow::Result<Vec<String>> {
        let mut conn = self.conn.clone();
        conn.zrangebyscore_limit(
            REFRESH_DUE_KEY,
            0,
            i64::try_from(now).unwrap_or(i64::MAX),
            0,
            isize::try_from(limit).unwrap_or(isize::MAX),
        )
        .await
        .context("read refresh schedule")
    }

    pub async fn lock_session_refresh(
        &self,
        session_id: &str,
        ttl_ms: u64,
    ) -> anyhow::Result<Option<String>> {
        let mut conn = self.conn.clone();
        let token = uuid::Uuid::now_v7().to_string();
        let set: Option<String> = redis::cmd("SET")
            .arg(format!("{{asm}}:refresh_lock:{session_id}"))
            .arg(&token)
            .arg("NX")
            .arg("PX")
            .arg(ttl_ms.max(1))
            .query_async(&mut conn)
            .await
            .context("acquire per-session refresh lock")?;
        Ok(set.is_some().then_some(token))
    }

    pub async fn unlock_session_refresh(
        &self,
        session_id: &str,
        owner_token: &str,
    ) -> anyhow::Result<()> {
        const UNLOCK: &str = r"
            if redis.call('GET', KEYS[1]) == ARGV[1] then
                return redis.call('DEL', KEYS[1])
            end
            return 0
        ";
        let mut conn = self.conn.clone();
        let _: i64 = redis::Script::new(UNLOCK)
            .key(format!("{{asm}}:refresh_lock:{session_id}"))
            .arg(owner_token)
            .invoke_async(&mut conn)
            .await
            .context("release per-session refresh lock")?;
        Ok(())
    }

    pub async fn store_idp_refresh(
        &self,
        session_id: &str,
        new_refresh_token: Option<&str>,
        access_expires_at: Option<u64>,
        next_due: u64,
    ) -> anyhow::Result<bool> {
        const STORE_LUA: &str = r"
            if redis.call('EXISTS', KEYS[1]) == 0 then return 0 end
            if ARGV[3] ~= '' then redis.call('HSET', KEYS[1], 'idp_refresh_token', ARGV[3]) end
            if ARGV[4] ~= '' then redis.call('HSET', KEYS[1], 'idp_access_expires_at', ARGV[4]) end
            redis.call('HSET', KEYS[1], 'idp_refresh_failures', '0')
            redis.call('ZADD', KEYS[2], ARGV[2], ARGV[1])
            return 1
        ";
        let mut conn = self.conn.clone();
        let stored: i64 = redis::Script::new(STORE_LUA)
            .key(session_key(session_id))
            .key(REFRESH_DUE_KEY)
            .arg(session_id)
            .arg(i64::try_from(next_due).unwrap_or(i64::MAX))
            .arg(new_refresh_token.unwrap_or(""))
            .arg(access_expires_at.map(|e| e.to_string()).unwrap_or_default())
            .invoke_async(&mut conn)
            .await
            .context("store IdP refresh (guarded)")?;
        Ok(stored == 1)
    }

    pub async fn bump_refresh_failures(&self, session_id: &str) -> anyhow::Result<Option<u64>> {
        const BUMP_LUA: &str = r"
            if redis.call('EXISTS', KEYS[1]) == 0 then return -1 end
            return redis.call('HINCRBY', KEYS[1], 'idp_refresh_failures', 1)
        ";
        let mut conn = self.conn.clone();
        let failures: i64 = redis::Script::new(BUMP_LUA)
            .key(session_key(session_id))
            .invoke_async(&mut conn)
            .await
            .context("bump refresh failures (guarded)")?;
        Ok((failures >= 0).then(|| u64::try_from(failures).unwrap_or(0)))
    }

    pub async fn reschedule_refresh(&self, session_id: &str, due_at: u64) -> anyhow::Result<()> {
        let mut conn = self.conn.clone();
        let _: i64 = conn
            .zadd(
                REFRESH_DUE_KEY,
                session_id,
                i64::try_from(due_at).unwrap_or(i64::MAX),
            )
            .await
            .context("reschedule refresh")?;
        Ok(())
    }

    pub async fn unschedule_refresh(&self, session_id: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.clone();
        let _: i64 = conn
            .zrem(REFRESH_DUE_KEY, session_id)
            .await
            .context("unschedule refresh")?;
        Ok(())
    }

    pub async fn janitor_pass(&self, now: u64, orphan_grace: u64) -> anyhow::Result<(u64, u64)> {
        let mut conn = self.conn.clone();
        let now_i = i64::try_from(now).unwrap_or(i64::MAX);
        let mut removed = 0u64;
        let mut backlog = 0u64;

        let stale_states: u64 = conn
            .zrembyscore(LOGIN_STATE_LIVE_KEY, 0, now_i)
            .await
            .context("trim expired login-state index")?;
        removed += stale_states;

        let orphan_cutoff = i64::try_from(now.saturating_sub(orphan_grace)).unwrap_or(0);
        let overdue: Vec<String> = conn
            .zrangebyscore(REFRESH_DUE_KEY, 0, now_i)
            .await
            .context("list overdue refresh entries")?;
        backlog += overdue.len() as u64;
        for sid in &overdue {
            let score: Option<i64> = conn
                .zscore(REFRESH_DUE_KEY, sid)
                .await
                .context("read refresh-due score")?;
            if score.is_none_or(|s| s > orphan_cutoff) {
                continue;
            }
            let exists: bool = conn
                .exists(session_key(sid))
                .await
                .context("check session existence for orphan")?;
            if !exists {
                let n: u64 = conn
                    .zrem(REFRESH_DUE_KEY, sid)
                    .await
                    .context("trim refresh-schedule orphan")?;
                removed += n;
            }
        }

        Ok((removed, backlog))
    }

    pub async fn guard_logout_jti(
        &self,
        iss: &str,
        jti: &str,
        ttl_seconds: u64,
    ) -> anyhow::Result<bool> {
        let mut conn = self.conn.clone();
        let set: Option<String> = redis::cmd("SET")
            .arg(logout_jti_key(iss, jti))
            .arg("1")
            .arg("NX")
            .arg("EX")
            .arg(ttl_seconds.max(1))
            .query_async(&mut conn)
            .await
            .context("guard logout jti (NX EX)")?;
        Ok(set.is_some())
    }

    pub async fn release_logout_jti(&self, iss: &str, jti: &str) -> anyhow::Result<()> {
        let mut conn = self.conn.clone();
        let _: i64 = conn
            .del(logout_jti_key(iss, jti))
            .await
            .context("release logout jti")?;
        Ok(())
    }

    pub async fn sessions_by_idp_sid(
        &self,
        iss: &str,
        idp_sid: &str,
    ) -> anyhow::Result<Vec<String>> {
        let mut conn = self.conn.clone();
        conn.smembers(sid_index_key(iss, idp_sid))
            .await
            .context("read sid index")
    }

    pub async fn sessions_by_idp_sub(
        &self,
        iss: &str,
        idp_sub: &str,
    ) -> anyhow::Result<Vec<String>> {
        let mut conn = self.conn.clone();
        conn.smembers(sub_index_key(iss, idp_sub))
            .await
            .context("read sub index")
    }

    pub async fn list_user_sessions(
        &self,
        tenant_id: &str,
        person_id: &str,
        now: u64,
    ) -> anyhow::Result<Vec<(String, SessionRecord)>> {
        let mut conn = self.conn.clone();
        let session_ids: Vec<String> = conn
            .zrangebyscore(
                user_sessions_key(tenant_id, person_id),
                format!("({now}"),
                "+inf",
            )
            .await
            .context("list user sessions by score")?;
        let mut out = Vec::with_capacity(session_ids.len());
        for sid in session_ids {
            if let Some(record) = self.load_session(&sid).await? {
                out.push((sid, record));
            }
        }
        Ok(out)
    }

    pub async fn revoke_session(&self, session_id: &str) -> anyhow::Result<bool> {
        let Some(r) = self.load_session(session_id).await? else {
            return Ok(false);
        };
        let mut conn = self.conn.clone();
        let mut pipe = redis::pipe();
        pipe.atomic();
        pipe.del(session_key(session_id)).ignore();
        pipe.del(jwt_key(session_id)).ignore();
        pipe.del(token_key(&r.current_token)).ignore();
        pipe.zrem(user_sessions_key(&r.tenant_id, &r.person_id), session_id)
            .ignore();
        if !r.impersonator_person_id.is_empty() {
            pipe.zrem(
                user_sessions_key(&r.tenant_id, &r.impersonator_person_id),
                session_id,
            )
            .ignore();
        }
        if let Some(sid) = &r.idp_sid {
            pipe.srem(sid_index_key(&r.idp_iss, sid), session_id)
                .ignore();
        }
        if !r.idp_sub.is_empty() {
            pipe.srem(sub_index_key(&r.idp_iss, &r.idp_sub), session_id)
                .ignore();
        }
        pipe.zrem(REFRESH_DUE_KEY, session_id).ignore();
        pipe.query_async::<()>(&mut conn)
            .await
            .context("revoke session pipeline")?;
        Ok(true)
    }

    pub async fn revoke_user_sessions(
        &self,
        tenant_id: &str,
        person_id: &str,
    ) -> anyhow::Result<u64> {
        let mut conn = self.conn.clone();
        let ukey = user_sessions_key(tenant_id, person_id);
        let session_ids: Vec<String> = conn
            .zrange(&ukey, 0, -1)
            .await
            .context("list user sessions")?;
        let mut revoked = 0u64;
        for sid in &session_ids {
            if self.revoke_session(sid).await? {
                revoked += 1;
            } else {
                let _: i64 = conn
                    .zrem(&ukey, sid)
                    .await
                    .context("trim stale session index")?;
            }
        }
        Ok(revoked)
    }
}
