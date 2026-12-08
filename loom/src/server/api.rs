use std::collections::BTreeMap;
use std::time::Duration;

use axum::Json;
use axum::extract::rejection::JsonRejection;
use axum::extract::{FromRequest, Path, Query, Request, State};
use axum::http::StatusCode;
use axum::response::{IntoResponse, Response};
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};

use super::{Shared, markdown};
use crate::clock::Ts;
use crate::domain::input::*;
use crate::domain::model::*;
use crate::domain::ops;
use crate::error::{Error, ErrorBody, ErrorCode};
use crate::store::{DecisionQuery, EventQuery, Reader, RunQuery, Store};

pub struct ApiError(pub Error);

impl From<Error> for ApiError {
    fn from(e: Error) -> ApiError {
        ApiError(e)
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        let status = match (self.0.code, self.0.exit) {
            (ErrorCode::NotFound, _) => StatusCode::NOT_FOUND,
            (_, 2) => StatusCode::BAD_REQUEST,
            (_, 3) | (_, 5) => StatusCode::CONFLICT,
            (_, 4) => StatusCode::TOO_MANY_REQUESTS,
            _ => StatusCode::INTERNAL_SERVER_ERROR,
        };
        (status, Json(ErrorBody { error: self.0 })).into_response()
    }
}

pub type ApiResult<T> = std::result::Result<T, ApiError>;

/// `Json` whose rejections are an `ErrorBody` like every other API error.
pub struct Body<T>(pub T);

impl<S: Send + Sync, T: DeserializeOwned> FromRequest<S> for Body<T> {
    type Rejection = ApiError;

    async fn from_request(req: Request, state: &S) -> Result<Self, ApiError> {
        Json::<T>::from_request(req, state)
            .await
            .map(|Json(v)| Body(v))
            .map_err(|e: JsonRejection| ApiError(Error::usage(e.body_text())))
    }
}

#[derive(Deserialize)]
pub struct BoardQuery {
    done_since: Option<String>,
}

pub async fn board(State(s): State<Shared>, Query(q): Query<BoardQuery>) -> ApiResult<Json<Board>> {
    let since: Option<Ts> = q.done_since.as_deref().map(str::parse).transpose()?;
    // CER-574: who works on what (the session cards) is read beside the rest, on another read connection.
    let (working, rest) = tokio::try_join!(
        async {
            let cards = shared_cards_at(&s).await?;
            Ok::<_, Error>((cards.0, ops::work::working_of(&cards.1)))
        },
        s.db.read(move |r, ctx| {
            let seq = r.last_seq()?;
            Ok((seq, ops::work::board_with(r, ctx, since, Default::default())?))
        })
    )?;
    let (seq, mut board) = rest;
    let (cards_seq, working) = working;
    board.seq = board_cursor(board.seq, seq, cards_seq);
    ops::work::set_working(&mut board, working);
    Ok(Json(board))
}

/// Review PR #106 r1 D-S4: the oldest snapshot the board was built from (its own, the read's, the cards'), so a
/// stream opened after it misses no change any of them lacked.
fn board_cursor(board: i64, read: i64, cards: i64) -> i64 {
    board.min(read).min(cards)
}

/// `WorkDetail` plus every markdown field rendered and sanitised, so the page never renders markdown itself,
/// and the item's lineage (issues, PRs, deploys, tags, prod).
#[derive(Serialize)]
pub struct WorkView {
    #[serde(flatten)]
    pub detail: WorkDetail,
    /// The pinned handoff note, latest version.
    pub handoff: Option<ops::handoff::Handoff>,
    pub html: Rendered,
    pub lineage: Option<ops::lineage::Lineage>,
    /// Comments, GitHub conversation and events, oldest first (`ops::thread`).
    pub thread: Vec<ThreadEntry>,
    /// Its children's progress; null for an item with none.
    pub progress: Option<ops::roadmap::Progress>,
    /// CER-493: commits, files, areas, overlaps, mistakes, room thread, Jira card and freshness.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub facts: Option<ops::item_facts::ItemFacts>,
}

#[derive(Serialize)]
pub struct Rendered {
    pub body: String,
    pub comments: BTreeMap<String, String>,
    pub evidence: BTreeMap<String, String>,
    pub handoff: String,
    /// Thread entry id to its rendered body, for entries with one.
    pub thread: BTreeMap<String, String>,
}

impl From<WorkDetail> for WorkView {
    fn from(detail: WorkDetail) -> WorkView {
        let html = Rendered {
            body: markdown::render(&detail.work.body_md),
            comments: detail.comments.iter().map(|c| (c.id.clone(), markdown::render(&c.body_md))).collect(),
            evidence: detail.evidence.iter().map(|e| (e.id.clone(), markdown::render(&e.body_md))).collect(),
            handoff: String::new(),
            thread: BTreeMap::new(),
        };
        WorkView { detail, handoff: None, html, lineage: None, thread: Vec::new(), progress: None, facts: None }
    }
}

pub async fn show(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let key = format!("work:{id}");
    let wid = id.clone();
    let seq =
        s.db.read(move |r, _| {
            let own = EventQuery { work_id: Some(wid), newest_first: true, limit: Some(1), ..Default::default() };
            Ok(fact_seq(r)?.max(r.events(&own)?.first().map_or(0, |e| e.seq)))
        })
        .await?;
    if let Some(v) = s.facts.get(&key, seq) {
        return Ok(Json(v));
    }
    let (detail, lineage, thread, handoff, progress, facts) =
        s.db.read(move |r, ctx| {
            let mut detail = ops::work::show(r, &id)?;
            ops::proof::fill(r, ctx.cfg, ctx.now, &mut detail)?;
            let lineage = ops::lineage::for_work(r, ctx.cfg, ctx.now, &detail.work)?;
            let thread = ops::thread::for_work(r, &id)?;
            let facts = ops::item_facts::for_work(r, ctx, &id)?;
            Ok((detail, lineage, thread, ops::handoff::get(r, &id)?, ops::roadmap::progress_of(r, ctx, &id)?, facts))
        })
        .await?;
    let mut view: WorkView = detail.into();
    view.progress = progress;
    view.facts = Some(facts);
    view.html.handoff = handoff.as_ref().map(|h| markdown::render(&h.body_md)).unwrap_or_default();
    view.handoff = handoff;
    view.lineage = Some(lineage);
    view.html.thread =
        thread.iter().filter_map(|e| Some((e.id.clone(), markdown::render(e.body_md.as_deref()?)))).collect();
    view.thread = thread;
    let v = serde_json::to_value(&view).map_err(|e| Error::internal(e.to_string()))?;
    s.facts.put(key, seq, v.clone());
    Ok(Json(v))
}

pub async fn create(State(s): State<Shared>, Body(input): Body<WorkCreate>) -> ApiResult<impl IntoResponse> {
    let created = s.db.write(move |tx, ctx| ops::work::create(tx, ctx, &input)).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn edit(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(input): Body<WorkEdit>,
) -> ApiResult<Json<Work>> {
    let work = s.db.write(move |tx, ctx| ops::work::edit(tx, ctx, &id, &input)).await?;
    Ok(Json(work))
}

pub async fn move_work(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<MoveRequest>,
) -> ApiResult<Json<Work>> {
    let work = s.db.write(move |tx, ctx| ops::work::move_with(tx, ctx, &id, &req)).await?;
    Ok(Json(work))
}

pub async fn plan_work(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<PlanRequest>,
) -> ApiResult<Json<Work>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::plan::plan(tx, ctx, &id, req.horizon, req.rank)).await?))
}

#[derive(Deserialize)]
pub struct RoadmapParams {
    done_since: Option<String>,
}

pub async fn roadmap(
    State(s): State<Shared>,
    Query(q): Query<RoadmapParams>,
) -> ApiResult<Json<ops::roadmap::Roadmap>> {
    let done_since: Option<Ts> = q.done_since.as_deref().map(str::parse).transpose()?;
    let q = ops::roadmap::RoadmapQuery { done_since, ..Default::default() };
    Ok(Json(s.db.read(move |r, ctx| ops::roadmap::roadmap(r, ctx, &q)).await?))
}

pub async fn roadmap_seen(State(s): State<Shared>, Body(req): Body<SeenRequest>) -> ApiResult<Json<serde_json::Value>> {
    let seen = s.db.write(move |tx, ctx| ops::roadmap::mark_seen(tx, ctx, req.seq)).await?;
    Ok(Json(serde_json::json!({ "seen_seq": seen })))
}

pub async fn decompose(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<DecomposeRequest>,
) -> ApiResult<Json<Decomposition>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::proposal::approve(tx, ctx, &id, &req.decision)).await?))
}

pub async fn today(State(s): State<Shared>) -> ApiResult<Json<ops::today::Today>> {
    // CER-572: Today sums the week's flow, Needs you and the team's load: kept until one of those facts changes (an
    // ask, an answer, a message, a run or session starting or ending, a stage change), or a minute passes.
    let seq = s.db.read(|r, _| today_seq(r)).await?;
    if let Some(v) = s.facts.get("today", seq) {
        return Ok(Json(serde_json::from_value(v).map_err(|e| Error::internal(e.to_string()))?));
    }
    let t = s.db.read(ops::today::today).await?;
    s.facts.put("today".into(), seq, serde_json::to_value(&t).map_err(|e| Error::internal(e.to_string()))?);
    Ok(Json(t))
}

fn today_seq(r: &dyn Reader) -> crate::error::Result<i64> {
    use crate::domain::event::ty;
    let mut max = kpi_seq(r)?;
    // The load line reads each live session's claims too, and "blocked" reads the blocked flag (no stage change).
    let today = [
        ty::MSG_SENT,
        ty::SESSION_STARTED,
        ty::SESSION_ENDED,
        ty::CLAIM_SET,
        ty::CLAIM_RELEASED,
        ty::WORK_BLOCKED,
        ty::WORK_UNBLOCKED,
        // The horizon (Blocked, Plans and the load read Now only), Needs you's gates and words, and the load limits.
        ty::WORK_PLANNED,
        ty::DECISION_SUPERSEDED,
        ty::DECISION_REWORDED,
        ty::DECISION_STAGED,
        ty::SETTING_SET,
    ];
    for k in today {
        let q = EventQuery { kinds: vec![k.into()], newest_first: true, limit: Some(1), ..Default::default() };
        max = max.max(r.events(&q)?.first().map_or(0, |e| e.seq));
    }
    Ok(max)
}

pub async fn overview(State(s): State<Shared>) -> ApiResult<Json<ops::roadmap::Overview>> {
    Ok(Json(s.db.read(ops::roadmap::overview).await?))
}

pub async fn planned(State(s): State<Shared>) -> ApiResult<Json<ops::plan::Planned>> {
    Ok(Json(s.db.read(ops::plan::planned).await?))
}

pub async fn plan_issue(State(s): State<Shared>, Body(req): Body<PlanIssueRequest>) -> ApiResult<impl IntoResponse> {
    let created = s.db.write(move |tx, ctx| ops::plan::plan_issue(tx, ctx, &req.issue, req.horizon)).await?;
    Ok((StatusCode::CREATED, Json(created)))
}

pub async fn park_issues(
    State(s): State<Shared>,
    Body(req): Body<crate::domain::input::ParkIssuesRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let parked = s.db.write(move |tx, ctx| ops::plan::park_issues(tx, ctx, &req.refs)).await?;
    Ok(Json(serde_json::json!({ "parked": parked })))
}

/// The handoff's versions, oldest first.
pub async fn get_handoff(
    State(s): State<Shared>,
    Path(id): Path<String>,
) -> ApiResult<Json<Vec<ops::handoff::Handoff>>> {
    Ok(Json(s.db.read(move |r, _| ops::handoff::history(r, &id)).await?))
}

pub async fn put_handoff(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<HandoffRequest>,
) -> ApiResult<Json<ops::handoff::Handoff>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::handoff::write(tx, ctx, &id, &req.body_md, false)).await?))
}

/// `GET /api/sessions/:id`: one session with its lane (runs, claims, areas), its messages and what it owns.
#[derive(Serialize)]
pub struct SessionView {
    pub session: Session,
    pub lane: Option<ops::home::SessionLane>,
    pub areas: Vec<ops::area::AreaOwner>,
    pub claims: Vec<Claim>,
    pub repos: Vec<String>,
    pub messages: Vec<ops::msg::Message>,
}

pub async fn session(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<SessionView>> {
    let view =
        s.db.read(move |r, ctx| {
            let session = r.session(&id)?.ok_or_else(|| Error::not_found("session", &id))?;
            let lane = ops::home::lane(r, ctx, &session)?;
            Ok(SessionView {
                areas: ops::area::active(r, ctx.now, Some(&id))?,
                claims: r.claims(Some(&id))?,
                repos: ops::area::session_repos(r, ctx.cfg, &session)?,
                messages: ops::msg::thread(r, ctx.now, &id)?,
                lane,
                session,
            })
        })
        .await?;
    Ok(Json(view))
}

/// The owner messages a session from the board; it reads it on its next turn.
pub async fn message_session(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<MessageRequest>,
) -> ApiResult<impl IntoResponse> {
    let sent = s.db.write(move |tx, ctx| ops::msg::send(tx, ctx, &id, &req.text)).await?;
    Ok((StatusCode::CREATED, Json(sent)))
}

#[derive(Deserialize)]
pub struct AreaRequest {
    repo: String,
    #[serde(default)]
    glob: Option<String>,
}

/// The owner releases a session's area claim.
pub async fn release_area(State(s): State<Shared>, Body(req): Body<AreaRequest>) -> ApiResult<Json<serde_json::Value>> {
    let gone = s.db.write(move |tx, ctx| ops::area::unclaim(tx, ctx, &req.repo, req.glob.as_deref())).await?;
    Ok(Json(serde_json::json!({ "released": gone })))
}

pub async fn comment(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<CommentRequest>,
) -> ApiResult<impl IntoResponse> {
    let c = s.db.write(move |tx, ctx| ops::comment::add(tx, ctx, &id, &req.body_md, req.mirror)).await?;
    Ok((StatusCode::CREATED, Json(c)))
}

pub async fn edit_comment(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<CommentEdit>,
) -> ApiResult<Json<Comment>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::comment::edit(tx, ctx, &id, &req.body_md)).await?))
}

pub async fn delete_comment(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<Comment>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::comment::delete(tx, ctx, &id)).await?))
}

pub async fn directory(State(s): State<Shared>) -> ApiResult<Json<ops::directory::Directory>> {
    Ok(Json(s.db.read(ops::directory::get).await?))
}

/// The Mistakes page: the filtered records (observed and human, agents' claims with `claims=true`) and their counts.
#[derive(Serialize, Deserialize)]
pub struct Mistakes {
    pub mistakes: Vec<Mistake>,
    pub stats: ops::mistake::Stats,
}

pub async fn mistakes(State(s): State<Shared>, Query(f): Query<ops::mistake::Filter>) -> ApiResult<Json<Mistakes>> {
    Ok(Json(
        s.db.read(move |r, ctx| {
            let stats = ops::mistake::stats(r, ctx.cfg, &f, ctx.now)?;
            let mistakes =
                ops::mistake::list(r, ctx.cfg, &ops::mistake::Filter { limit: Some(f.limit.unwrap_or(200)), ..f })?;
            Ok(Mistakes { mistakes, stats })
        })
        .await?,
    ))
}

/// The owner's note on a mistake (human), with the checkable fields it sets.
#[derive(Deserialize)]
pub struct MistakeNoteRequest {
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub detected_by: Option<DetectedBy>,
    #[serde(default)]
    pub fix: Option<String>,
    #[serde(default)]
    pub impact: Option<String>,
}

pub async fn note_mistake(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<MistakeNoteRequest>,
) -> ApiResult<Json<Mistake>> {
    let a = ops::mistake::Annotation {
        detected_by: req.detected_by,
        fix: req.fix,
        impact: req.impact,
        note: req.text,
        ..Default::default()
    };
    Ok(Json(s.db.write(move |tx, ctx| ops::mistake::note(tx, ctx, &id, &a).map(|r| r.mistake)).await?))
}

/// The Learning page: escaped and caught per week, the classes, the guards, flakes and the review metrics.
pub async fn learning(State(s): State<Shared>) -> ApiResult<Json<ops::learning::Learning>> {
    Ok(Json(s.db.read(|r, ctx| ops::learning::page(r, ctx.cfg, ctx.now)).await?))
}

/// The room: live sessions and their subagents with presence, and the last day's messages.
pub async fn room(State(s): State<Shared>) -> ApiResult<Json<ops::room::Room>> {
    Ok(Json(s.db.read(|r, ctx| ops::room::who(r, ctx, true)).await?))
}

pub async fn views(State(s): State<Shared>) -> ApiResult<Json<Vec<ops::views::SavedView>>> {
    Ok(Json(s.db.read(|r, _| ops::views::get(r)).await?))
}

pub async fn put_views(
    State(s): State<Shared>,
    Body(views): Body<Vec<ops::views::SavedView>>,
) -> ApiResult<Json<Vec<ops::views::SavedView>>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::views::put(tx, ctx, views)).await?))
}

#[derive(Deserialize)]
pub struct InsightsQuery {
    window: Option<String>,
}

pub async fn insights(
    State(s): State<Shared>,
    Query(q): Query<InsightsQuery>,
) -> ApiResult<Json<crate::kpi::insights::Insights>> {
    // CER-572: the insights read every item, run, PR and decision; kept until a fact they count changes (or a minute).
    // An empty `window=` is a bad window (400), never the cached answer for no window.
    let key = format!("insights:{:?}", q.window);
    let seq = s.db.read(|r, _| kpi_seq(r)).await?;
    if let Some(v) = s.facts.get(&key, seq) {
        return Ok(Json(serde_json::from_value(v).map_err(|e| Error::internal(e.to_string()))?));
    }
    let report = s.db.read(move |r, ctx| crate::kpi::insights::query(r, ctx.cfg, ctx.now, q.window.as_deref())).await?;
    s.facts.put(key, seq, serde_json::to_value(&report).map_err(|e| Error::internal(e.to_string()))?);
    Ok(Json(report))
}

/// CER-572: the newest fact the KPIs and insights count: the cached reads' facts, the item state and stage changes,
/// reviews, failed checks and runs starting or ending.
fn kpi_seq(r: &dyn Reader) -> crate::error::Result<i64> {
    let mut max = fact_seq(r)?;
    use crate::domain::event::ty;
    let runs = [
        ty::RUN_STARTED,
        ty::RUN_ENDED,
        ty::RUN_LOST,
        ty::RUN_QUEUED,
        ty::RUN_ERROR,
        ty::RUN_REVIVED,
        ty::RUN_REOPENED,
        ty::RUN_RESUMED,
        ty::RUN_USAGE,
        ty::WORK_CREATED,
    ];
    for k in crate::kpi::EVENT_TYPES.iter().chain(runs.iter()) {
        let q = EventQuery { kinds: vec![(*k).into()], newest_first: true, limit: Some(1), ..Default::default() };
        max = max.max(r.events(&q)?.first().map_or(0, |e| e.seq));
    }
    Ok(max)
}

pub async fn feed(State(s): State<Shared>, Query(q): Query<ops::feed::FeedFilter>) -> ApiResult<Json<ops::feed::Feed>> {
    Ok(Json(s.db.read(move |r, ctx| ops::feed::page(r, ctx, &q)).await?))
}

#[derive(Deserialize)]
pub struct ProgressQuery {
    weeks: Option<u32>,
}

pub async fn progress(
    State(s): State<Shared>,
    Query(q): Query<ProgressQuery>,
) -> ApiResult<Json<ops::progress::Progress>> {
    Ok(Json(s.db.read(move |r, ctx| ops::progress::progress(r, ctx, q.weeks)).await?))
}

pub async fn team(State(s): State<Shared>) -> ApiResult<Json<ops::progress::Team>> {
    Ok(Json(s.db.read(ops::progress::team).await?))
}

#[derive(Deserialize)]
pub struct EventsQuery {
    after: Option<i64>,
    limit: Option<usize>,
}

pub async fn events(State(s): State<Shared>, Query(q): Query<EventsQuery>) -> ApiResult<Json<Vec<Event>>> {
    let query = EventQuery {
        after_seq: Some(q.after.unwrap_or(0)),
        limit: Some(q.limit.unwrap_or(200).clamp(1, 1000)),
        ..Default::default()
    };
    Ok(Json(s.db.read(move |r, _| r.events(&query)).await?))
}

#[derive(Deserialize)]
pub struct DecisionsQuery {
    state: Option<String>,
}

pub async fn decisions(State(s): State<Shared>, Query(q): Query<DecisionsQuery>) -> ApiResult<Json<Vec<Decision>>> {
    let state: DecisionState = q.state.as_deref().unwrap_or("open").parse()?;
    let query = DecisionQuery { states: vec![state], ..Default::default() };
    Ok(Json(s.db.read(move |r, _| ops::decide::list(r, &query)).await?))
}

pub async fn answer(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<AnswerRequest>,
) -> ApiResult<Json<Decision>> {
    let how = ops::decide::How { relayed: false, context: req.context.clone(), picked: false };
    let d = s.db.write(move |tx, ctx| ops::decide::answer_with(tx, ctx, &id, &req.answer, &how)).await??;
    Ok(Json(d))
}

pub async fn supersede(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<SupersedeRequest>,
) -> ApiResult<Json<Decision>> {
    let how = ops::decide::How::default();
    let d = s.db.write(move |tx, ctx| ops::decide::supersede(tx, ctx, &id, &req.answer, &req.reason, &how)).await?;
    Ok(Json(d))
}

pub async fn conflicts(State(s): State<Shared>) -> ApiResult<Json<Vec<ops::decide::Conflict>>> {
    Ok(Json(s.db.read(move |r, ctx| ops::decide::conflicts(r, ctx.now)).await?))
}

#[derive(Deserialize)]
pub struct TrainQuery {
    pub repo: Option<String>,
}

/// Responses computed from PRs, evidence, deploys, releases and decisions, kept until one of those facts changes
/// (or a minute passes, for the ages they show): the train took 3.8 s and an item page 3.2 s on the live record.
/// The second field makes a cold computation single-flight (`once`).
#[derive(Default)]
pub struct FactCache(
    std::sync::Mutex<BTreeMap<String, (i64, std::time::Instant, serde_json::Value)>>,
    tokio::sync::Mutex<()>,
);

const FACT_KINDS: &[&str] = &[
    "pr.opened",
    "pr.updated",
    "pr.merged",
    "pr.closed",
    "pr.linked",
    "pr.unlinked",
    "pr.ci",
    "evidence.added",
    "evidence.superseded",
    "deploy.finished",
    "release.recorded",
    "release.verified",
    "release.amended",
    "council.checked",
    "decision.asked",
    "decision.answered",
    "decision.dropped",
    "decision.done",
    "work.edited",
    "work.stage_changed",
    "commit.seen",
    "install.recorded",
];
const FACT_TTL: Duration = Duration::from_secs(60);

impl FactCache {
    pub(super) fn get(&self, key: &str, seq: i64) -> Option<serde_json::Value> {
        let m = self.0.lock().ok()?;
        m.get(key).filter(|(s, at, _)| *s == seq && at.elapsed() < FACT_TTL).map(|(_, _, v)| v.clone())
    }

    /// The cached value, else `compute`'s, computed once however many requests miss together: the others wait for
    /// it and read what it put (CER-316 review S5).
    pub(super) async fn once<F, Fut>(
        &self,
        key: String,
        seq: i64,
        compute: F,
    ) -> crate::error::Result<serde_json::Value>
    where
        F: FnOnce() -> Fut,
        Fut: std::future::Future<Output = crate::error::Result<serde_json::Value>>,
    {
        if let Some(v) = self.get(&key, seq) {
            return Ok(v);
        }
        let _flight = self.1.lock().await;
        if let Some(v) = self.get(&key, seq) {
            return Ok(v);
        }
        let v = compute().await?;
        self.put(key, seq, v.clone());
        Ok(v)
    }

    pub(super) fn put(&self, key: String, seq: i64, v: serde_json::Value) {
        if let Ok(mut m) = self.0.lock() {
            if m.len() > 200 {
                m.clear();
            }
            m.insert(key, (seq, std::time::Instant::now(), v));
        }
    }
}

/// The newest of the facts the cached reads depend on.
pub(super) fn fact_seq(r: &dyn Reader) -> crate::error::Result<i64> {
    let mut max = 0;
    for k in FACT_KINDS {
        let q = EventQuery { kinds: vec![(*k).into()], newest_first: true, limit: Some(1), ..Default::default() };
        max = max.max(r.events(&q)?.first().map_or(0, |e| e.seq));
    }
    Ok(max)
}

pub async fn train(State(s): State<Shared>, Query(q): Query<TrainQuery>) -> ApiResult<Json<serde_json::Value>> {
    let key = format!("train:{}", q.repo.as_deref().unwrap_or(""));
    let seq = s.db.read(|r, _| fact_seq(r)).await?;
    if let Some(v) = s.facts.get(&key, seq) {
        return Ok(Json(v));
    }
    let t = s.db.read(move |r, ctx| ops::train::train(r, ctx.cfg, ctx.now, q.repo.as_deref())).await?;
    let v = serde_json::to_value(&t).map_err(|e| Error::internal(e.to_string()))?;
    s.facts.put(key, seq, v.clone());
    Ok(Json(v))
}

pub async fn done(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<Decision>> {
    let d = s.db.write(move |tx, ctx| ops::decide::done(tx, ctx, &id)).await?;
    Ok(Json(d))
}

pub async fn drop(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<Decision>> {
    let d = s.db.write(move |tx, ctx| ops::decide::drop(tx, ctx, &id, None)).await?;
    Ok(Json(d))
}

#[derive(Deserialize)]
pub struct KpiQuery {
    window: Option<String>,
    by: Option<String>,
}

/// A person grouping (`by=actor`) or a bad window is a usage error: 400.
pub async fn kpi(State(s): State<Shared>, Query(q): Query<KpiQuery>) -> ApiResult<Json<crate::kpi::KpiReport>> {
    // CER-572: as the insights, kept until a fact they count changes (or a minute).
    let key = format!("kpi:{:?}:{:?}", q.window, q.by);
    let seq = s.db.read(|r, _| kpi_seq(r)).await?;
    if let Some(v) = s.facts.get(&key, seq) {
        return Ok(Json(serde_json::from_value(v).map_err(|e| Error::internal(e.to_string()))?));
    }
    let report =
        s.db.read(move |r, ctx| crate::kpi::query(r, ctx.cfg, ctx.now, q.window.as_deref(), q.by.as_deref())).await?;
    s.facts.put(key, seq, serde_json::to_value(&report).map_err(|e| Error::internal(e.to_string()))?);
    Ok(Json(report))
}

pub async fn capacity(State(s): State<Shared>) -> ApiResult<Json<Capacity>> {
    Ok(Json(s.db.read(ops::capacity::compute).await?))
}

/// `GET /api/coord`: the Coordination page (CER-200) plus the machine's health.
#[derive(Serialize)]
pub struct CoordView {
    #[serde(flatten)]
    pub coord: ops::coord::Coord,
    pub facts: crate::domain::health::Facts,
    pub health: crate::domain::health::Verdict,
    pub guard: crate::domain::health::GuardConfig,
}

/// How long a probe of the machine's processes and ports is shown before it is taken again.
const HOST_EVERY: Duration = Duration::from_secs(5);

/// What `coord` shows of the machine: listening ports, OrbStack's processes, the host name, facts and health.
pub type HostProbe = (
    Vec<crate::host::Proc>,
    Vec<crate::host::Proc>,
    String,
    crate::domain::health::Facts,
    crate::domain::health::Verdict,
);

async fn probe_host(cfg: crate::config::Config) -> crate::error::Result<HostProbe> {
    tokio::task::spawn_blocking(move || {
        let pids = crate::host::named(ops::process::ORBSTACK);
        let rss = crate::host::rss(&pids);
        let orb: Vec<crate::host::Proc> = pids
            .iter()
            .map(|p| crate::host::Proc {
                pid: *p,
                command: ops::process::ORBSTACK.into(),
                rss_bytes: rss.get(p).copied(),
                ..Default::default()
            })
            .collect();
        let (facts, health) = super::machine::health(&cfg);
        (crate::host::listeners(), orb, crate::host::hostname(), facts, health)
    })
    .await
    .map_err(|e| Error::internal(e.to_string()))
}

pub async fn coord(State(s): State<Shared>) -> ApiResult<Json<CoordView>> {
    let cfg = s.db.read(|_, ctx| Ok(ctx.cfg.clone())).await?;
    let probe = s.host.once(HOST_EVERY, || probe_host(cfg)).await?;
    let (listeners, orbstack, host, facts, health) = probe.as_ref().clone();
    let (coord, guard) =
        s.db.read(move |r, ctx| {
            let seen = ops::process::Seen {
                listeners: &listeners,
                orbstack: &orbstack,
                host: &host,
                alive: &crate::host::alive,
            };
            let procs = ops::process::view(r, ctx, &seen)?.into_iter().filter(|p| p.alive).collect();
            Ok((ops::coord::view(r, ctx, procs)?, ctx.cfg.guard.clone()))
        })
        .await?;
    Ok(Json(CoordView { coord, facts, health, guard }))
}

pub async fn status(State(s): State<Shared>) -> ApiResult<Json<Status>> {
    Ok(Json(s.db.read(ops::status::status).await?))
}

/// `GET /api/agents` (`ops::home::agents`).
pub async fn agents(State(s): State<Shared>) -> ApiResult<Json<Vec<ops::home::Agent>>> {
    Ok(Json(s.db.read(ops::home::agents).await?))
}

/// `GET /api/home`: needs me, live now, up next, the sync's health and the machine strip.
#[derive(Serialize)]
pub struct HomeView {
    #[serde(flatten)]
    pub home: ops::home::Home,
    pub machine: super::machine::Machine,
    /// `loom serve --demo`: the data is the demo's, not the owner's board.
    pub demo: bool,
    /// The board build this server serves (`assets::build_id`); an open tab on another build offers a reload.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
}

pub async fn home(State(s): State<Shared>) -> ApiResult<Json<HomeView>> {
    use ops::home::{HomePart, home_part};
    // CER-574: the three sections read side by side, each on a read connection of its own.
    let head = s.db.read(|r, ctx| {
        Ok((home_part(r, ctx, HomePart::Head)?, r.locks()?, ops::grant::active(r, ctx.now)?, ctx.cfg.clone(), ctx.now))
    });
    let live = s.db.read(|r, ctx| home_part(r, ctx, HomePart::Live));
    let rest = s.db.read(|r, ctx| home_part(r, ctx, HomePart::Rest));
    let ((head, locks, grant, cfg, now), live, rest) = tokio::try_join!(head, live, rest)?;
    let ctx = super::worker::owner(&cfg, now);
    let home = ops::home::assemble(&ctx, head, live, rest);
    let machine = tokio::task::spawn_blocking(move || super::machine::read(&cfg, locks, grant))
        .await
        .map_err(|e| Error::internal(e.to_string()))?;
    Ok(Json(HomeView { home, machine, demo: s.demo, build: super::assets::build_id() }))
}

pub async fn sync_health(State(s): State<Shared>) -> ApiResult<Json<crate::gh::pipeline::SyncHealth>> {
    Ok(Json(s.db.read(|r, _| crate::gh::pipeline::SyncHealth::read(r)).await?))
}

/// The owner asks for a sync now; the background sync picks it up within seconds.
pub async fn sync_now(State(s): State<Shared>) -> ApiResult<StatusCode> {
    s.db.write(|tx, ctx| tx.set_meta(crate::gh::pipeline::REQUESTED_KEY, &ctx.now.to_string())).await?;
    Ok(StatusCode::ACCEPTED)
}

#[derive(Deserialize)]
pub struct PrLinkRequest {
    pr: String,
    #[serde(default)]
    reason: Option<String>,
}

/// The owner accepts a proposed PR link (CER-275) from the item page: `work link`.
pub async fn link_pr(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<PrLinkRequest>,
) -> ApiResult<Json<Pr>> {
    crate::gh::parse_pr_url(&req.pr)?;
    Ok(Json(s.db.write(move |tx, ctx| crate::gh::sync::link_pr(tx, ctx, &id, &req.pr)).await?))
}

/// The owner dismisses a proposed PR link: `work unlink` with the reason.
pub async fn dismiss_pr(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<PrLinkRequest>,
) -> ApiResult<Json<Pr>> {
    crate::gh::parse_pr_url(&req.pr)?;
    let reason = req.reason.unwrap_or_else(|| "not this item's PR (dismissed on the board)".into());
    Ok(Json(s.db.write(move |tx, ctx| crate::gh::sync::unlink_pr(tx, ctx, &id, &req.pr, &reason)).await?))
}

#[derive(Deserialize)]
pub struct IssueRequest {
    issue: String,
}

pub async fn link_issue(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<IssueRequest>,
) -> ApiResult<impl IntoResponse> {
    let l = s.db.write(move |tx, ctx| ops::issue::link(tx, ctx, &id, &req.issue)).await?;
    Ok((StatusCode::CREATED, Json(l)))
}

pub async fn unlink_issue(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<IssueRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let gone = s.db.write(move |tx, ctx| ops::issue::unlink(tx, ctx, &id, &req.issue)).await?;
    Ok(Json(serde_json::json!({ "unlinked": gone })))
}

#[derive(Deserialize)]
pub struct ClaimRequest {
    kind: ClaimKind,
    target: String,
}

/// The owner releases a session's claim (so another session may merge or take the work).
pub async fn release_claim(
    State(s): State<Shared>,
    Body(req): Body<ClaimRequest>,
) -> ApiResult<Json<serde_json::Value>> {
    let gone = s.db.write(move |tx, ctx| ops::claim::release(tx, ctx, req.kind, &req.target)).await?;
    Ok(Json(serde_json::json!({ "released": gone })))
}

#[derive(Deserialize)]
pub struct NameRequest {
    name: String,
}

pub async fn name_session(
    State(s): State<Shared>,
    Path(id): Path<String>,
    Body(req): Body<NameRequest>,
) -> ApiResult<Json<Session>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::claim::name_session(tx, ctx, Some(&id), &req.name)).await?))
}

fn work_ref(r: &dyn Reader, id: Option<&str>) -> crate::error::Result<Option<WorkRef>> {
    Ok(match id {
        Some(id) => r.work(id)?.map(|w| WorkRef::from(&w)),
        None => None,
    })
}

/// A page's timeline holds this many of the newest events; a long run's tool calls run to thousands.
const TIMELINE_MAX: usize = 2000;

/// The newest events, in the order they happened: by time, then by seq for events written in the same instant.
fn timeline(r: &dyn Reader, q: EventQuery) -> crate::error::Result<Vec<Event>> {
    let mut events = r.events(&EventQuery { newest_first: true, limit: Some(TIMELINE_MAX), ..q })?;
    events.sort_by(|a, b| a.ts.cmp(&b.ts).then(a.seq.cmp(&b.seq)));
    Ok(events)
}

/// `GET /api/runs/:id`: one run with its item, parent, children and event timeline.
#[derive(Serialize)]
pub struct RunView {
    pub run: Run,
    pub work: Option<WorkRef>,
    pub parent: Option<Run>,
    pub children: Vec<Run>,
    pub events: Vec<Event>,
    /// Each shown run's name by id: `Kaze`, `Kaze/builder-1`.
    pub names: BTreeMap<String, String>,
}

pub async fn run(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<RunView>> {
    let view =
        s.db.read(move |r, _| {
            let run = r.run(&id)?.ok_or_else(|| Error::not_found("run", &id))?;
            let parent = match &run.parent_run_id {
                Some(p) => r.run(p)?,
                None => None,
            };
            let children = r.runs(&RunQuery { parent_run_id: Some(id.clone()), ..Default::default() })?;
            let events = timeline(r, EventQuery { run_id: Some(id.clone()), ..Default::default() })?;
            let mut names = BTreeMap::new();
            for x in std::iter::once(&run).chain(parent.as_ref()).chain(&children) {
                names.insert(x.id.clone(), ops::names::run_name(r, x)?);
            }
            Ok(RunView { work: work_ref(r, run.work_id.as_deref())?, run, parent, children, events, names })
        })
        .await?;
    Ok(Json(view))
}

/// `GET /api/decisions/:id`: one decision with its item and event timeline.
#[derive(Serialize)]
pub struct DecisionView {
    pub decision: Decision,
    pub work: Option<WorkRef>,
    pub events: Vec<Event>,
    /// Each answer, oldest first, with where it came from; superseded and conflicting ones included.
    pub answers: Vec<ops::decide::AnswerStep>,
    /// Open conflicts naming this decision.
    pub conflicts: Vec<ops::decide::Conflict>,
    /// A plan approval answered by an agent relaying the owner: it waits for the owner's own Approve and create, as
    /// `work decompose --approved-by` refuses it until then (CER-611).
    pub owner_confirms: bool,
}

pub async fn decision(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<DecisionView>> {
    let view =
        s.db.read(move |r, ctx| {
            let decision = ops::decide::get(r, &id)?;
            let events = timeline(r, EventQuery { decision_id: Some(id.clone()), ..Default::default() })?;
            let answers = ops::decide::history(r, &id)?;
            let conflicts = ops::decide::conflicts(r, ctx.now)?
                .into_iter()
                .filter(|c| c.decision == id || c.other.as_deref() == Some(id.as_str()))
                .collect();
            let owner_confirms = match decision.work_id.as_deref().map(|w| r.work(w)).transpose()?.flatten() {
                Some(parent) if decision.state != DecisionState::Open => {
                    ops::proposal::waits_on_owner(r, ctx, &decision, &parent)?
                }
                _ => false,
            };
            Ok(DecisionView {
                work: work_ref(r, decision.work_id.as_deref())?,
                decision,
                events,
                answers,
                conflicts,
                owner_confirms,
            })
        })
        .await?;
    Ok(Json(view))
}

/// A text attachment longer than this downloads instead of rendering inside the task.
const TASK_INLINE_BYTES: usize = 256 * 1024;

pub async fn task(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<ops::decide::TaskView>> {
    let (d, files) =
        s.db.call(move |app| {
            let (d, artefacts) =
                app.db.read(|r| Ok((ops::decide::get(r, &id)?, ops::artefact::of_decision(r, &id)?)))?;
            if d.kind != DecisionKind::Task {
                return Err(Error::usage(format!("{} is a {}, not a task", d.id, d.kind)));
            }
            let dir = ops::artefact::dir(app.db.path());
            let files = artefacts
                .into_iter()
                .map(|a| {
                    let text = (!a.is_image() && a.stored.bytes <= TASK_INLINE_BYTES)
                        .then(|| std::fs::read_to_string(ops::artefact::file(&dir, &a.stored)).ok())
                        .flatten();
                    (a, text)
                })
                .collect::<Vec<_>>();
            Ok((d, files))
        })
        .await?;
    let files = files
        .into_iter()
        .map(|(artefact, md)| ops::decide::TaskFile {
            html: md.as_deref().map(markdown::render),
            text: md.as_deref().map(markdown::plain),
            artefact,
        })
        .collect();
    Ok(Json(ops::decide::TaskView { html: markdown::render(&d.ask), text: markdown::plain(&d.ask), id: d.id, files }))
}

#[derive(Serialize)]
pub struct ReleaseRow {
    #[serde(flatten)]
    pub release: Release,
    pub work: Vec<WorkRef>,
    /// CER-506: the sync recorded it from its tag's passing prod deploy; nobody ran `release record`.
    pub detected: bool,
    /// D-642: it passed its prod checks, or a later checked release of its services covers it.
    pub checked: bool,
    /// Not checked `CHECKS_DUE` after it was recorded.
    pub checks_missing: bool,
}

/// `GET /api/releases`: each service's prod tag and what merged into each branch since (`gh::release::status`),
/// the recorded releases (newest first) with the work they shipped, and when GitHub data was last synced
/// (`at` is the server's now).
#[derive(Serialize)]
pub struct ReleasesView {
    pub at: Ts,
    pub synced_at: Option<Ts>,
    pub services: Vec<crate::gh::release::ServiceStatus>,
    pub releases: Vec<ReleaseRow>,
    /// Release leases held now: who is cutting a prod tag for which service.
    pub leases: Vec<ops::lock::Lease>,
}

pub async fn releases(State(s): State<Shared>) -> ApiResult<Json<ReleasesView>> {
    let view =
        s.db.read(|r, ctx| {
            let mut releases = r.releases()?;
            releases.sort_by_key(|r| std::cmp::Reverse(r.recorded_at));
            let services = crate::gh::release::status(r, &ctx.cfg.gh)?;
            let detected: std::collections::BTreeSet<String> = r
                .events(&EventQuery {
                    kinds: vec![crate::domain::event::ty::RELEASE_RECORDED.into()],
                    ..Default::default()
                })?
                .into_iter()
                .filter(|e| e.source == Source::Sync)
                .filter_map(|e| e.subject)
                .collect();
            let checked = crate::domain::project::checked_releases(r, i64::MAX - 1)?;
            let due = ops::truth::CHECKS_DUE.as_secs() as i64;
            let rows = releases
                .into_iter()
                .map(|release| {
                    let work = release
                        .work_ids
                        .iter()
                        .filter_map(|id| work_ref(r, Some(id)).transpose())
                        .collect::<crate::error::Result<Vec<_>>>()?;
                    let is_checked = checked.contains(&release.id);
                    Ok(ReleaseRow {
                        detected: detected.contains(&release.id),
                        checked: is_checked,
                        checks_missing: !is_checked && ctx.now.secs_since(release.recorded_at) >= due,
                        release,
                        work,
                    })
                })
                .collect::<crate::error::Result<Vec<_>>>()?;
            Ok(ReleasesView {
                at: ctx.now,
                synced_at: r.prs_synced_at()?,
                services,
                releases: rows,
                leases: ops::lock::release_leases(r, ctx.now)?,
            })
        })
        .await?;
    Ok(Json(view))
}

pub async fn preview(Body(req): Body<PreviewRequest>) -> Json<Preview> {
    Json(Preview { html: markdown::render(&req.body_md) })
}

/// The most texts one render call takes: a room page's messages and the asks beside them.
const RENDER_MAX: usize = 600;

pub async fn render(Body(req): Body<RenderRequest>) -> ApiResult<Json<Vec<RenderedText>>> {
    if req.items.len() > RENDER_MAX {
        return Err(Error::usage(format!("render takes at most {RENDER_MAX} texts at once")).into());
    }
    Ok(Json(
        req.items
            .iter()
            .map(|i| RenderedText {
                html: markdown::render(&i.text),
                preview: i.cut.and_then(|n| markdown::cut(&i.text, n)).map(markdown::render),
            })
            .collect(),
    ))
}

#[derive(Deserialize)]
pub struct SearchQuery {
    #[serde(default)]
    q: String,
    #[serde(default)]
    limit: Option<usize>,
}

/// The board's ⌘K and `/search`: always the owner's view (finished items damped, every session included).
pub async fn search(
    State(s): State<Shared>,
    Query(q): Query<SearchQuery>,
) -> ApiResult<Json<crate::search::engine::Results>> {
    let limit = q.limit.unwrap_or(20).clamp(1, crate::search::engine::MAX_ROWS);
    let embed = Some(s.search.embed());
    Ok(Json(
        s.search
            .call(move |db, cfg, now| {
                let req = crate::search::engine::Request { q: q.q, limit, now: Some(now), embed, ..Default::default() };
                crate::search::engine::search(db, cfg, &req)
            })
            .await?,
    ))
}

#[derive(Deserialize)]
pub struct ChatQuery {
    session: String,
    at: i64,
}

/// CER-655: the conversation around a message, as the search hit "lands in it".
#[derive(Serialize)]
pub struct ChatView {
    pub session_id: String,
    pub session: Option<String>,
    pub lines: Vec<crate::search::transcript::ChatLine>,
    /// The hit's index in `lines`.
    pub focus: Option<usize>,
    /// The Claude account folder the transcript is in, and the command that reopens the chat in a terminal there.
    pub account: Option<String>,
    pub resume: String,
}

/// A path under the home folder written from `~` (the shell expands it, and the page names no home folder).
fn tilde(p: &std::path::Path) -> String {
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    match home.as_ref().and_then(|h| p.strip_prefix(h).ok()) {
        Some(rest) => format!("~/{}", rest.display()),
        None => p.display().to_string(),
    }
}

/// `GET /api/search/chat?session=&at=`: the messages around transcript line `at` of a session (CER-655).
pub async fn search_chat(State(s): State<Shared>, Query(q): Query<ChatQuery>) -> ApiResult<Json<ChatView>> {
    let sid = q.session.clone();
    if sid.is_empty() || !sid.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return Err(Error::usage("session is a session id").into());
    }
    let (path, session) = {
        let sid = sid.clone();
        s.search
            .call(move |db, _, _| Ok((db.source_ending(&format!("{sid}.jsonl"))?, db.session_names()?.remove(&sid))))
            .await?
    };
    let Some(path) = path.map(std::path::PathBuf::from).filter(|p| p.exists()) else {
        return Err(Error::not_found("transcript of session", &sid).into());
    };
    let (lines, focus) = crate::search::transcript::conversation(&path, q.at, 6).map_err(Error::from)?;
    let account = crate::search::transcript::account_dir(&path);
    let cwd = {
        let sid = sid.clone();
        s.db.read(move |r, _| Ok(r.session(&sid)?.and_then(|x| x.cwd))).await?
    };
    let home = std::env::var_os("HOME").map(std::path::PathBuf::from);
    let config = account.as_ref().filter(|a| home.as_ref().is_none_or(|h| *a != &h.join(".claude")));
    // Review B1: every word quoted for the shell it is pasted into.
    let dir = config.map(|a| ops::reach::home_word(a, home.as_deref()));
    let resume = ops::reach::resume_line(cwd.as_deref(), dir.as_deref(), "claude --resume ".into(), &sid);
    Ok(Json(ChatView {
        session_id: sid,
        session,
        lines,
        focus,
        account: account.map(|a| tilde(&a)),
        resume,
    }))
}

#[derive(Deserialize)]
pub struct PreviewQuery {
    id: String,
}

#[derive(Serialize)]
pub struct SearchPreview {
    #[serde(flatten)]
    pub preview: crate::search::engine::Preview,
    pub html: String,
}

/// One doc for the preview drawer: a prompt, an answer, a report or a doc section, rendered and sanitised.
pub async fn search_preview(State(s): State<Shared>, Query(q): Query<PreviewQuery>) -> ApiResult<Json<SearchPreview>> {
    let id = q.id.clone();
    let p = s.search.call(move |db, _, _| crate::search::engine::preview(db, &id)).await?;
    let p = p.ok_or_else(|| Error::new(ErrorCode::NotFound, format!("no search doc {}", q.id)))?;
    let html = markdown::render(&p.text);
    Ok(Json(SearchPreview { preview: p, html }))
}

#[derive(Deserialize)]
pub struct SearchLogBody {
    q: String,
    results: i64,
    #[serde(default)]
    clicked_rank: Option<i64>,
    #[serde(default)]
    ms_to_click: Option<i64>,
}

/// One board search, logged when the palette closes or a row opens (queries only; 30 days).
pub async fn search_log(State(s): State<Shared>, Json(b): Json<SearchLogBody>) -> ApiResult<Json<serde_json::Value>> {
    use crate::store::search::{KEEP_DAYS, REPHRASE_S};
    let q: String = b.q.trim().chars().take(200).collect();
    if q.is_empty() {
        return Ok(Json(serde_json::json!({ "logged": false })));
    }
    s.search
        .write(move |db, now| {
            let window = now.minus(std::time::Duration::from_secs(REPHRASE_S as u64)).to_string();
            let cutoff = now.minus(std::time::Duration::from_secs(KEEP_DAYS as u64 * 86_400)).to_string();
            let entry = crate::store::search::LogEntry {
                at: now.to_string(),
                query: q,
                results: b.results,
                clicked_rank: b.clicked_rank,
                ms_to_click: b.ms_to_click,
            };
            db.log_search(&entry, &window, &cutoff)
        })
        .await?;
    Ok(Json(serde_json::json!({ "logged": true })))
}

/// Insights' search tile: the last 30 days of board searches.
pub async fn search_stats(State(s): State<Shared>) -> ApiResult<Json<crate::store::search::LogStats>> {
    use crate::store::search::KEEP_DAYS;
    Ok(Json(
        s.search
            .call(|db, _, now| {
                db.log_stats(&now.minus(std::time::Duration::from_secs(KEEP_DAYS as u64 * 86_400)).to_string())
            })
            .await?,
    ))
}

pub async fn search_log_clear(State(s): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    let n = s.search.write(|db, _| db.clear_log()).await?;
    Ok(Json(serde_json::json!({ "cleared": n })))
}

#[derive(Deserialize)]
pub struct MarkBody {
    q: String,
    id: String,
}

/// The "this was the one" key: the query and this row go into the eval file as a new case.
pub async fn search_mark(State(s): State<Shared>, Json(b): Json<MarkBody>) -> ApiResult<Json<serde_json::Value>> {
    let n = s
        .search
        .call(move |db, cfg, now| {
            let path = cfg
                .search
                .eval_file
                .as_deref()
                .map(crate::search::index::expand_home)
                .ok_or_else(|| Error::usage("no [search] eval_file is set"))?;
            let d = db.doc_by_key(&b.id)?.ok_or_else(|| Error::usage(format!("no search doc {}", b.id)))?;
            let key = crate::search::eval::key_for(&d.key, &d.title, &d.target, d.work_id.as_deref())
                .ok_or_else(|| Error::usage(format!("{} has no eval key", b.id)))?;
            let q: String = b.q.trim().chars().take(200).collect();
            crate::search::eval::append_case(&path, &q, &key, &now.to_string()).map(|n| (n, key))
        })
        .await?;
    Ok(Json(serde_json::json!({ "case": n.0, "key": n.1 })))
}

#[derive(Deserialize)]
pub struct RelatedQuery {
    id: String,
}

/// The item page's Related block: at most 5 rows near the item in meaning, none when nothing clears the floor.
pub async fn search_related(
    State(s): State<Shared>,
    Query(q): Query<RelatedQuery>,
) -> ApiResult<Json<Vec<crate::search::engine::Row>>> {
    use crate::search::related;
    Ok(Json(
        s.search
            .call(move |db, cfg, _| {
                let scope = crate::search::engine::reader_scope(false, None);
                related::related(db, cfg, &related::row_of(&q.id, cfg), related::RELATED_MAX, None, &scope)
            })
            .await?,
    ))
}

/// The palette's empty state: the owner's last 3 prompts.
pub async fn search_recent(State(s): State<Shared>) -> ApiResult<Json<Vec<crate::search::engine::Row>>> {
    Ok(Json(s.search.call(|db, cfg, _| crate::search::engine::recent_prompts(db, cfg, 3)).await?))
}

pub async fn not_found() -> ApiError {
    ApiError(Error::new(ErrorCode::NotFound, "no such API route"))
}

#[derive(Deserialize)]
pub struct RoomPost {
    #[serde(default)]
    pub to: Option<String>,
    pub text: String,
    #[serde(default)]
    pub work: Option<String>,
    #[serde(default)]
    pub reply_to: Option<String>,
    /// `request` (the composer's /ask) or `handoff`; a reply when `reply_to` is set, else an fyi.
    #[serde(default)]
    pub kind: Option<String>,
    /// A request's deadline: a duration from now ("30m").
    #[serde(default)]
    pub by: Option<String>,
    /// Files an upload kept (`POST /api/room/uploads`), sent with the message (CER-316).
    #[serde(default)]
    pub files: Vec<super::desk::FileRef>,
}

/// The owner speaks in the room: to a member (`to`), or in answer to a message (`reply_to`), as the owner.
pub async fn room_post(State(s): State<Shared>, Body(req): Body<RoomPost>) -> ApiResult<impl IntoResponse> {
    use ops::msg::Kind;
    let kind = match (req.reply_to.is_some(), req.kind.as_deref()) {
        (true, _) => Kind::Reply,
        (false, None | Some("fyi")) => Kind::Fyi,
        (false, Some("request")) => Kind::Request,
        (false, Some("handoff")) => Kind::Handoff,
        (false, Some(k)) => {
            return Err(Error::usage(format!("unknown message kind {k:?}: fyi, request or handoff")).into());
        }
    };
    if kind == Kind::Handoff && req.work.is_none() {
        return Err(Error::usage("a handoff names its item (/handoff in an item's channel)").into());
    }
    let by = match req.by.as_deref() {
        Some(d) => Some(crate::clock::parse_duration(d)?),
        None => None,
    };
    let text = req.text;
    let (to, work, reply_to, refs) = (req.to, req.work, req.reply_to, req.files);
    let dir = s.db.call(|app| Ok(ops::artefact::dir(app.db.path()))).await?;
    let sent =
        s.db.write(move |tx, ctx| {
            let work = match work {
                Some(w) => Some(ops::need_work(&*tx, &w)?.id),
                None => None,
            };
            let desk = ops::desk::target(&*tx, ctx, to.as_deref(), reply_to.as_deref())?;
            let files = super::desk::attach(tx, ctx, &dir, &refs, work.as_deref(), desk.as_deref())?;
            let post = ops::msg::Post {
                kind,
                to,
                text,
                work,
                reply_to,
                by: by.map(|d| ctx.now.plus(d)),
                files,
                ..Default::default()
            };
            ops::msg::post(tx, ctx, &post)
        })
        .await?;
    Ok((StatusCode::CREATED, Json(sent)))
}

#[derive(Deserialize)]
pub struct StreamQuery {
    #[serde(default)]
    pub channel: Option<String>,
    #[serde(default)]
    pub before: Option<i64>,
    /// Show loom's own notices too (quiet by default).
    #[serde(default)]
    pub notices: bool,
}

pub async fn room_channels(State(s): State<Shared>) -> ApiResult<Json<Vec<ops::channel::Channel>>> {
    Ok(Json(s.db.read(|r, ctx| ops::channel::channels(r, ctx)).await?))
}

pub async fn room_stream(State(s): State<Shared>, Query(q): Query<StreamQuery>) -> ApiResult<Json<ops::channel::Page>> {
    let channel = q.channel.unwrap_or_else(|| ops::channel::ALL.to_string());
    Ok(Json(s.db.read(move |r, ctx| ops::channel::stream(r, ctx, &channel, q.before, q.notices)).await?))
}

#[derive(Deserialize)]
pub struct ReadReq {
    pub channel: String,
    #[serde(default)]
    pub upto: Option<i64>,
}

/// The owner read a channel (Esc, or scrolling to its end); `all` marks every channel read.
pub async fn room_read(State(s): State<Shared>, Body(req): Body<ReadReq>) -> ApiResult<Json<ops::channel::Read>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::channel::mark_read(tx, ctx, &req.channel, req.upto)).await?))
}

/// One message with its replies and receipts: the thread pane.
pub async fn room_message(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<ops::room::MessageView>> {
    Ok(Json(s.db.read(move |r, ctx| ops::room::show(r, ctx, &id)).await?))
}

#[derive(Deserialize)]
pub struct RoomSearch {
    pub q: String,
    #[serde(default)]
    pub work: Option<String>,
}

pub async fn room_search(State(s): State<Shared>, Query(q): Query<RoomSearch>) -> ApiResult<Json<ops::room::Found>> {
    Ok(Json(
        s.db.read(move |r, ctx| ops::room::search(r, ctx, &q.q, q.work.as_deref(), ops::room::SEARCH_LIMIT)).await?,
    ))
}

#[derive(Deserialize)]
pub struct Since {
    #[serde(default)]
    pub hours: Option<u64>,
}

/// Threads (items with messages) of the last `hours` (default a week), newest first.
pub async fn room_threads(
    State(s): State<Shared>,
    Query(q): Query<Since>,
) -> ApiResult<Json<Vec<ops::room::ThreadSummary>>> {
    let hours = q.hours.unwrap_or(24 * 7).min(24 * 90);
    Ok(Json(s.db.read(move |r, ctx| ops::room::threads(r, ctx.now.minus(Duration::from_secs(hours * 3600)))).await?))
}

#[derive(Serialize)]
pub struct RoomThread {
    pub work: String,
    pub title: String,
    pub messages: Vec<ops::msg::Message>,
    pub pins: Vec<ops::pin::Pin>,
    pub artefacts: Vec<ops::artefact::Artefact>,
}

pub async fn room_thread(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<RoomThread>> {
    Ok(Json(
        s.db.read(move |r, ctx| {
            let w = ops::need_work(r, &id)?;
            Ok(RoomThread {
                messages: ops::room::thread(r, ctx, &w.id)?,
                pins: ops::pin::list(r, Some(&w.id), false)?,
                artefacts: ops::artefact::list(r, Some(&w.id))?,
                work: w.id,
                title: w.title,
            })
        })
        .await?,
    ))
}

pub async fn room_digest(State(s): State<Shared>, Query(q): Query<Since>) -> ApiResult<Json<ops::room::Digest>> {
    let hours = q.hours.unwrap_or(24).min(24 * 30);
    Ok(Json(
        s.db.read(move |r, ctx| ops::room::digest(r, ctx.now, ctx.now.minus(Duration::from_secs(hours * 3600))))
            .await?,
    ))
}

pub async fn pins(State(s): State<Shared>) -> ApiResult<Json<Vec<ops::pin::Pin>>> {
    Ok(Json(s.db.read(|r, _| ops::pin::list(r, None, true)).await?))
}

#[derive(Deserialize)]
pub struct PinRequest {
    pub text: String,
    #[serde(default)]
    pub kind: ops::pin::PinKind,
    #[serde(default)]
    pub work: Option<String>,
}

pub async fn add_pin(State(s): State<Shared>, Body(req): Body<PinRequest>) -> ApiResult<impl IntoResponse> {
    let p = s.db.write(move |tx, ctx| ops::pin::add(tx, ctx, req.kind, &req.text, req.work.as_deref())).await?;
    Ok((StatusCode::CREATED, Json(p)))
}

pub async fn remove_pin(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<ops::pin::Pin>> {
    Ok(Json(s.db.write(move |tx, ctx| ops::pin::remove(tx, ctx, &id, None)).await?))
}

#[derive(Deserialize)]
pub struct WorkFilter {
    #[serde(default)]
    pub work: Option<String>,
}

pub async fn artefacts(
    State(s): State<Shared>,
    Query(q): Query<WorkFilter>,
) -> ApiResult<Json<Vec<ops::artefact::Artefact>>> {
    Ok(Json(s.db.read(move |r, _| ops::artefact::list(r, q.work.as_deref())).await?))
}

/// The stored file. Text is served as plain text and every file as an attachment-safe body: nothing an
/// artefact holds runs in the board's origin.
pub async fn artefact_file(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Response> {
    let (a, bytes) =
        s.db.call(move |app| {
            let a = app.db.read(|r| ops::artefact::get(r, &id))?;
            let path = ops::artefact::file(&ops::artefact::dir(app.db.path()), &a.stored);
            let bytes = std::fs::read(&path).map_err(|_| Error::not_found("artefact file", &a.id))?;
            Ok((a, bytes))
        })
        .await?;
    let disposition = if a.is_image() { "inline" } else { "attachment" };
    let name: String = a.name.chars().filter(|c| c.is_ascii_alphanumeric() || "._-".contains(*c)).collect();
    Ok((
        [
            (axum::http::header::CONTENT_TYPE, a.stored.mime.clone()),
            (axum::http::header::CONTENT_DISPOSITION, format!("{disposition}; filename=\"{name}\"")),
            (axum::http::header::CACHE_CONTROL, "private, max-age=31536000, immutable".to_string()),
        ],
        bytes,
    )
        .into_response())
}

/// `GET /api/review`: every repo's effective review profile (CER-233), each line with its source. The clones are
/// read off the database thread.
pub async fn review(State(s): State<Shared>) -> ApiResult<Json<Vec<ops::review::Profile>>> {
    let (cfg, edits) = s.db.read(|r, ctx| Ok((ctx.cfg.clone(), ops::review::all_edits(r)?))).await?;
    let all = tokio::task::spawn_blocking(move || ops::review::profiles(&cfg, edits))
        .await
        .map_err(|e| Error::internal(format!("review profiles: {e}")))?;
    Ok(Json(all))
}

#[derive(Deserialize)]
pub struct ReviewEdit {
    pub body_md: String,
    pub why: Option<String>,
}

/// `PUT /api/review/:repo`: the owner's board layer for a repo with no REVIEW.md, a new version.
pub async fn put_review(
    State(s): State<Shared>,
    Path(repo): Path<String>,
    Body(req): Body<ReviewEdit>,
) -> ApiResult<Json<ops::review::Profile>> {
    let (cfg, edits) =
        s.db.write(move |tx, ctx| {
            ops::review::set(tx, ctx, &repo, &req.body_md, req.why.as_deref())?;
            let key = ops::review::key_of(ctx.cfg, &repo)?;
            Ok((ctx.cfg.clone(), (key.clone(), ops::review::edits(&*tx, &key)?)))
        })
        .await?;
    let profile = tokio::task::spawn_blocking(move || ops::review::profile(&cfg, &edits.0, edits.1))
        .await
        .map_err(|e| Error::internal(format!("review profile: {e}")))??;
    Ok(Json(profile))
}

/// `GET /api/settings` (CER-202): what the Settings page shows, read-only: where the config came from, where a user
/// config would go, the heavy-run guard limits and the version.
#[derive(Serialize)]
pub struct Settings {
    pub config: String,
    pub user_config: Option<String>,
    pub guard: crate::domain::health::GuardConfig,
    pub version: &'static str,
    /// `[gh] name_prefixes`: what a repo's short label drops.
    pub repo_prefixes: Vec<String>,
    /// The limits in force (a setting, else loom.toml's default) and the pools.
    pub capacity: CapacityView,
}

#[derive(Serialize)]
pub struct CapacityView {
    pub builders: u32,
    pub builders_default: u32,
    pub heavy: u32,
    pub heavy_default: u32,
    pub pools: BTreeMap<String, ops::capacity::PoolConfig>,
}

fn capacity_view(r: &dyn Reader, cfg: &crate::config::Config) -> crate::error::Result<CapacityView> {
    let s = ops::capacity::settings(r)?;
    Ok(CapacityView {
        builders: ops::capacity::builders_limit(r, cfg)?,
        builders_default: cfg.capacity.builders,
        heavy: ops::lock::holders(r, cfg, "heavy")?,
        heavy_default: cfg.domain.get("heavy").map_or(1, |d| d.holders.max(1)),
        pools: s.pools,
    })
}

pub async fn settings(State(s): State<Shared>) -> ApiResult<Json<Settings>> {
    let (config, guard, repo_prefixes, capacity) =
        s.db.read(|r, ctx| {
            let c = ctx.cfg;
            Ok((c.source.clone(), c.guard.clone(), c.gh.name_prefixes.clone(), capacity_view(r, c)?))
        })
        .await?;
    let user_config = crate::config::Config::user_dir().map(|d| d.join("loom.toml").display().to_string());
    Ok(Json(Settings { config, user_config, guard, version: env!("CARGO_PKG_VERSION"), repo_prefixes, capacity }))
}

#[derive(Deserialize)]
pub struct CapacityEdit {
    pub builders: Option<u32>,
    pub heavy: Option<u32>,
    pub pool: Option<PoolEdit>,
    pub remove_pool: Option<String>,
    pub why: Option<String>,
}

#[derive(Deserialize)]
pub struct PoolEdit {
    pub name: String,
    #[serde(flatten)]
    pub pool: ops::capacity::PoolConfig,
}

/// `POST /api/capacity`: the owner changes limits or pools from the Settings page; in force at the next admit.
pub async fn set_capacity(State(s): State<Shared>, Body(req): Body<CapacityEdit>) -> ApiResult<Json<CapacityView>> {
    use ops::capacity::Change;
    let mut changes = Vec::new();
    changes.extend(req.builders.map(Change::Builders));
    changes.extend(req.heavy.map(|n| Change::Holders("heavy".into(), n)));
    changes.extend(req.pool.map(|p| Change::Pool(p.name, p.pool)));
    changes.extend(req.remove_pool.map(Change::RemovePool));
    if changes.is_empty() {
        return Err(Error::usage("nothing to change").into());
    }
    Ok(Json(
        s.db.write(move |tx, ctx| {
            for c in changes {
                ops::capacity::set(tx, ctx, c, req.why.as_deref())?;
            }
            capacity_view(&*tx, ctx.cfg)
        })
        .await?,
    ))
}

/// CER-489: the item's approved plan, live (`loom plan show`); null when it has none.
pub async fn live_plan(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let live = s.db.read(move |r, ctx| ops::proposal::live(r, ctx, &id)).await?;
    Ok(Json(serde_json::to_value(live).map_err(|e| Error::internal(e.to_string()))?))
}

/// CER-491: the plan's management report as Markdown and as the board's HTML. Reading it changes nothing.
pub async fn plan_report(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let r = s.db.read(move |r, ctx| ops::report::plan_report(r, ctx, &id)).await?;
    report_json(r)
}

/// CER-491: sends the report: records it (`report.recorded`), so the next one says what moved since.
pub async fn record_plan_report(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<serde_json::Value>> {
    let r = s.db.write(move |tx, ctx| ops::report::record(tx, ctx, &id)).await?;
    report_json(r)
}

fn report_json(r: ops::report::PlanReport) -> ApiResult<Json<serde_json::Value>> {
    let html = super::markdown::render(&r.markdown);
    let mut v = serde_json::to_value(r).map_err(|e| Error::internal(e.to_string()))?;
    v["html"] = html.into();
    Ok(Json(v))
}

/// CER-574: the session cards, computed once for the reads a page opens at the same moment: a request that arrives
/// while they are being computed takes that answer; one that comes after computes them again.
pub(super) async fn shared_cards(s: &Shared) -> crate::error::Result<Vec<ops::cards::Card>> {
    Ok(shared_cards_at(s).await?.1.clone())
}

/// The session cards and the newest event their read saw (one computation shared by the requests waiting on it).
pub(super) async fn shared_cards_at(s: &Shared) -> crate::error::Result<std::sync::Arc<(i64, Vec<ops::cards::Card>)>> {
    let db = s.db.clone();
    s.cards
        .once(Duration::ZERO, || async move { db.read(|r, ctx| Ok((r.last_seq()?, ops::cards::cards(r, ctx)?))).await })
        .await
}

/// CER-581: the facts behind an item's stage, for the item page's "Why this state" (`ops::why`).
pub async fn why(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<ops::why::Why>> {
    Ok(Json(s.db.read(move |r, ctx| ops::why::why(r, ctx, &id)).await?))
}

/// CER-589: the owner's daily digest from facts (`ops::digest`).
pub async fn digest(State(s): State<Shared>) -> ApiResult<Json<ops::digest::Digest>> {
    Ok(Json(s.db.read(ops::digest::digest).await?))
}

/// CER-589: a plan's burn-up, its scope and what reached prod day by day.
pub async fn burn_up(State(s): State<Shared>, Path(id): Path<String>) -> ApiResult<Json<ops::digest::BurnUp>> {
    Ok(Json(s.db.read(move |r, ctx| ops::digest::burn_up(r, ctx, &id)).await?))
}

#[derive(Deserialize)]
pub struct FlowQuery {
    weeks: Option<u32>,
}

/// CER-589: weekly throughput, cycle times, aging work, the Monte Carlo forecast and DORA's five (`ops::forecast`).
pub async fn flow(State(s): State<Shared>, Query(q): Query<FlowQuery>) -> ApiResult<Json<ops::forecast::Flow>> {
    let weeks = q.weeks.unwrap_or(12).clamp(2, 52);
    Ok(Json(s.db.read(move |r, ctx| ops::forecast::flow(r, ctx, weeks)).await?))
}

/// CER-574: this server's own timing of each route since it started (`perf`).
pub async fn perf(State(s): State<Shared>) -> Json<super::perf::Snapshot> {
    Json(s.perf.snapshot())
}

/// CER-503: every open epic's progress row, at risk first (`ops::epic_rows`).
pub async fn epic_rows(State(s): State<Shared>) -> ApiResult<Json<Vec<ops::epic_rows::EpicRow>>> {
    Ok(Json(s.db.read(|r, ctx| ops::epic_rows::rows(r, ctx)).await?))
}

/// CER-503: one epic's progress row, or null for an item without children.
pub async fn epic_row(
    State(s): State<Shared>,
    Path(id): Path<String>,
) -> ApiResult<Json<Option<ops::epic_rows::EpicRow>>> {
    Ok(Json(s.db.read(move |r, ctx| ops::epic_rows::row(r, ctx, &id)).await?))
}

#[cfg(test)]
mod fact_cache_tests {
    use super::*;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    // CER-316 review S5: concurrent misses for one key compute once; the others read what it put.
    #[test]
    fn concurrent_misses_compute_once() {
        let rt = tokio::runtime::Builder::new_multi_thread().worker_threads(2).enable_all().build().unwrap();
        let cache = Arc::new(FactCache::default());
        let runs = Arc::new(AtomicUsize::new(0));
        let call = |cache: Arc<FactCache>, runs: Arc<AtomicUsize>| async move {
            cache
                .once("room.items".into(), 7, || async move {
                    runs.fetch_add(1, Ordering::SeqCst);
                    tokio::time::sleep(Duration::from_millis(100)).await;
                    Ok(serde_json::json!([1]))
                })
                .await
        };
        let (a, b, c) = rt.block_on(async {
            tokio::join!(
                tokio::spawn(call(cache.clone(), runs.clone())),
                tokio::spawn(call(cache.clone(), runs.clone())),
                tokio::spawn(call(cache.clone(), runs.clone()))
            )
        });
        for v in [a, b, c] {
            assert_eq!(v.unwrap().unwrap(), serde_json::json!([1]));
        }
        assert_eq!(runs.load(Ordering::SeqCst), 1, "one computation for three concurrent misses");
        let again = rt.block_on(cache.once("room.items".into(), 8, || async { Ok(serde_json::json!([2])) })).unwrap();
        assert_eq!(again, serde_json::json!([2]), "a newer fact computes again");
    }
}

#[cfg(test)]
mod board_cursor_tests {
    /// Review PR #106 r1 D-S4: the board's cursor is the oldest snapshot it was built from. Cards read at 5 (a waited
    /// on computation), the rest at 6: the stream must start after 5, or the card change at 6 is skipped.
    #[test]
    fn r1_d_s4_the_board_cursor_is_the_oldest_of_its_reads() {
        assert_eq!(super::board_cursor(6, 6, 5), 5);
        assert_eq!(super::board_cursor(4, 6, 5), 4);
        assert_eq!(super::board_cursor(7, 6, 9), 6);
    }
}
