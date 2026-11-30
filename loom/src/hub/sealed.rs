//! CER-632: the hub's part in sending secrets and files end to end. It keeps each laptop's public key beside its
//! token and stores copies sealed on the sender's laptop, one per recipient laptop: ciphertext, the label, who and
//! when. It can't open them. Taking one copy deletes every copy of the send; anything untaken goes after 24 hours;
//! the audit keeps who sent what label to whom and when, never a value.

use std::sync::Arc;

use axum::Json;
use axum::extract::{Path, State};
use axum::http::HeaderMap;
use axum::response::{IntoResponse, Response};
use serde::Deserialize;
use serde_json::json;

use super::HubState;
use super::api::{ApiResult, blocking, laptop_token, unauthorized};
use super::model::{LaptopKey, SealedCopy};
use crate::domain::team::sealed::{self as e2e, SealedKind};
use crate::error::Error;

/// The biggest request body a send may be: one file's sealed copy in base64, and its fields.
pub const BODY_MAX: usize = 15 * 1024 * 1024;
/// The most sends from one person that may wait for one laptop.
pub const WAITING_PER_SENDER: i64 = 20;
/// The most ciphertext that may wait for one laptop, from everyone.
pub const WAITING_BYTES: i64 = 200 * 1024 * 1024;

macro_rules! laptop {
    ($s:expr, $h:expr) => {
        match laptop_token(&$s, &$h).await? {
            Some(t) => t,
            None => return Ok(unauthorized("a laptop token is required (Authorization: Bearer)")),
        }
    };
}

#[derive(Deserialize)]
pub struct KeyReq {
    public_key: String,
    secrets: bool,
    files: bool,
    #[serde(default = "yes")]
    attachments: bool,
}

fn yes() -> bool {
    true
}

/// A laptop registers its public key and whether it takes secrets and files now (its owner's switches).
pub async fn put_key(State(s): State<Arc<HubState>>, headers: HeaderMap, Json(k): Json<KeyReq>) -> ApiResult<Response> {
    let t = laptop!(s, headers);
    if !e2e::valid_public(&k.public_key) {
        return Err(Error::usage("a laptop public key is 64 hex characters").into());
    }
    let row = LaptopKey {
        token_id: t.id,
        person_id: t.person_id,
        public_key: k.public_key.to_ascii_lowercase(),
        secrets: k.secrets,
        files: k.files,
        updated_at: s.now(),
        attachments: k.attachments,
    };
    let db = s.db.clone();
    blocking(move || db.put_key(&row)).await?;
    Ok(Json(json!({"registered": true})).into_response())
}

/// A person's live laptops' public keys, and what each takes: what a sender seals to.
pub async fn keys(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(person): Path<String>,
) -> ApiResult<Response> {
    laptop!(s, headers);
    let db = s.db.clone();
    Ok(Json(blocking(move || db.keys_of(&person)).await?).into_response())
}

#[derive(Deserialize)]
pub struct SendReq {
    send_id: String,
    kind: SealedKind,
    to_person: String,
    to_token: String,
    label: String,
    name: Option<String>,
    size: i64,
    nonce: String,
    ciphertext: String,
}

/// One sealed copy for one of the recipient's laptops. Refused when that laptop doesn't take the kind now, when the
/// sender's laptop has no registered key, or when it is bigger than the kind allows.
pub async fn send(State(s): State<Arc<HubState>>, headers: HeaderMap, Json(r): Json<SendReq>) -> ApiResult<Response> {
    let t = laptop!(s, headers);
    let label = e2e::check_label(&r.label)?;
    if r.send_id.is_empty() || r.send_id.len() > 64 || !r.send_id.chars().all(|c| c.is_ascii_alphanumeric()) {
        return Err(Error::usage("a send id is a ULID").into());
    }
    if r.ciphertext.len() > e2e::max_ciphertext_b64(r.kind) || r.size < 0 || r.size as usize > r.kind.max_bytes() {
        return Err(Error::usage(format!("a {} is at most {} bytes", r.kind.as_str(), r.kind.max_bytes())).into());
    }
    if r.nonce.len() > 64 {
        return Err(Error::usage("a nonce is 24 bytes").into());
    }
    let (db, now) = (s.db.clone(), s.now());
    let stored = blocking(move || {
        db.purge_sealed(now)?;
        let from = db.key_of_token(&t.id)?.ok_or_else(|| {
            Error::refused("this laptop has no key on the hub yet: `loom link sync` registers it, then send again")
        })?;
        let to = db.key_of_token(&r.to_token)?.filter(|k| k.person_id == r.to_person).ok_or_else(|| {
            Error::usage(format!("{} has no such linked laptop; fetch their keys again", r.to_person))
        })?;
        let takes = match r.kind {
            SealedKind::Secret => to.secrets,
            SealedKind::File => to.files,
            SealedKind::Attachment => to.attachments,
        };
        if !takes {
            return Err(Error::refused(format!(
                "{} has switched {}s off on that laptop ({} = off)",
                r.to_person,
                r.kind.as_str(),
                r.kind.setting()
            )));
        }
        let (from_sender, bytes) = db.sealed_load(&to.token_id, &t.person_id)?;
        if from_sender >= WAITING_PER_SENDER || bytes + r.ciphertext.len() as i64 > WAITING_BYTES {
            return Err(Error::refused(format!(
                "{} already has {} of yours waiting (or too much waiting from everyone): wait until they open them",
                r.to_person, from_sender
            )));
        }
        let copy = SealedCopy {
            send_id: r.send_id,
            to_token: to.token_id,
            to_person: to.person_id,
            from_person: t.person_id,
            from_key: from.public_key,
            kind: r.kind.as_str().to_string(),
            label,
            name: r.name.as_deref().and_then(e2e::clean_name),
            size: r.size,
            nonce: r.nonce,
            ciphertext: r.ciphertext,
            created_at: now,
            expires_at: now.plus(e2e::KEEP_FOR),
        };
        db.insert_sealed(&copy)
    })
    .await?;
    Ok(Json(json!({"stored": stored})).into_response())
}

/// What waits for this laptop: who sent what label, never the ciphertext.
pub async fn waiting(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    let t = laptop!(s, headers);
    let (db, now) = (s.db.clone(), s.now());
    let rows = blocking(move || {
        db.purge_sealed(now)?;
        db.sealed_for(&t.id)
    })
    .await?;
    Ok(Json(rows).into_response())
}

/// This laptop's copy of a send, once: every copy of the send is deleted as it is handed out.
pub async fn take(State(s): State<Arc<HubState>>, headers: HeaderMap, Path(id): Path<String>) -> ApiResult<Response> {
    let t = laptop!(s, headers);
    let (db, now) = (s.db.clone(), s.now());
    let got = blocking(move || {
        db.purge_sealed(now)?;
        db.take_sealed(&id, &t.id, now)
    })
    .await?;
    match got {
        Some(c) => Ok(Json(c).into_response()),
        None => Err(Error::usage(
            "that send is gone: taken already (on another of your laptops), expired, or never sent to this laptop",
        )
        .into()),
    }
}

/// The signed-in person's audit: the secrets and files they sent or got, by label, sender, recipient and time.
pub async fn audit(State(s): State<Arc<HubState>>, headers: HeaderMap) -> ApiResult<Response> {
    let Some(p) = super::api::person(&s, &headers, false).await? else {
        return Ok(unauthorized("not signed in: /hub/login"));
    };
    let (db, now) = (s.db.clone(), s.now());
    let rows = blocking(move || {
        db.purge_sealed(now)?;
        db.sealed_audit(Some(&p))
    })
    .await?;
    Ok(Json(rows).into_response())
}

/// The sender takes a send back (a send that failed part way): every copy of it still on the hub goes.
pub async fn withdraw(
    State(s): State<Arc<HubState>>,
    headers: HeaderMap,
    Path(id): Path<String>,
) -> ApiResult<Response> {
    let t = laptop!(s, headers);
    let (db, now) = (s.db.clone(), s.now());
    let n = blocking(move || db.withdraw_sealed(&id, &t.person_id, now)).await?;
    Ok(Json(json!({"withdrawn": n})).into_response())
}
