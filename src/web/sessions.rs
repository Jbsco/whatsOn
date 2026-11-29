/*******************************************************************************
 *  Sessions - a queue for each client, and one for everyone (#120)
 *
 *  The queue used to be one list that every client shared, so two viewers
 *  moved each other's playback. Each client now has a session of its own
 *  with its own queue. The old shared queue stays as the session named
 *  "Everyone".
 ******************************************************************************/

use axum::{extract::State, http::StatusCode, Json};
use chrono::{DateTime, Duration, Utc};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::sync::RwLock;

use crate::shared_state::{PlaylistQueue, SavedQueue};
use crate::web::AppState;

/// Id of the session that every client can use: the queue from before
/// sessions existed.
pub const EVERYONE: &str = "everyone";

/// How long a session with items is kept after its last use.
const KEEP_DAYS: i64 = 30;

/// Longest nickname kept.
const NICKNAME_MOST: usize = 40;

/// How long a client counts as present after it last said so. Clients say
/// so every five seconds.
const PRESENT_SECONDS: i64 = 20;

/// One client that is in a session now.
#[derive(Debug, Clone, PartialEq)]
struct Member {
    client: String,
    nickname: String,
    seen: DateTime<Utc>,
}

/// Who is in a session, in the order they came, and who drives it. Only the
/// driver may change the queue or its playback while anyone is present.
#[derive(Debug, Clone, Default, PartialEq)]
struct Crew {
    members: Vec<Member>,
    driver: Option<String>,
}

impl Crew {
    /// Drops members who have not been heard from, and gives the wheel to
    /// whoever has been here longest when the driver is among them.
    fn settle(&mut self, now: DateTime<Utc>) {
        self.members
            .retain(|m| now - m.seen <= Duration::seconds(PRESENT_SECONDS));
        let driver_here = self
            .driver
            .as_ref()
            .is_some_and(|d| self.members.iter().any(|m| &m.client == d));
        if !driver_here {
            self.driver = self.members.first().map(|m| m.client.clone());
        }
    }

    /// A client says that it is here.
    fn present(&mut self, client: &str, nickname: &str, now: DateTime<Utc>) {
        match self.members.iter_mut().find(|m| m.client == client) {
            Some(member) => {
                member.seen = now;
                member.nickname = nickname.to_string();
            }
            None => self.members.push(Member {
                client: client.to_string(),
                nickname: nickname.to_string(),
                seen: now,
            }),
        }
        self.settle(now);
    }

    /// A client says that it goes.
    fn leave(&mut self, client: &str, now: DateTime<Utc>) {
        self.members.retain(|m| m.client != client);
        self.settle(now);
    }

    /// Whether `client` may change the queue: always when nobody is present,
    /// and otherwise only as the driver.
    fn may_drive(&mut self, client: &str, now: DateTime<Utc>) -> bool {
        self.settle(now);
        match &self.driver {
            None => true,
            Some(driver) => driver == client,
        }
    }

    /// The driver gives the wheel to another member. False when `from` does
    /// not drive or `to` is not here.
    fn hand_off(&mut self, from: &str, to: &str, now: DateTime<Utc>) -> bool {
        self.settle(now);
        let allowed =
            self.driver.as_deref() == Some(from) && self.members.iter().any(|m| m.client == to);
        if allowed {
            self.driver = Some(to.to_string());
        }
        allowed
    }

    fn view(&self) -> CrewView {
        CrewView {
            driver: self.driver.clone(),
            driver_name: self.driver.as_ref().and_then(|d| {
                self.members
                    .iter()
                    .find(|m| &m.client == d)
                    .map(|m| m.nickname.clone())
            }),
            members: self
                .members
                .iter()
                .map(|m| MemberView {
                    client: m.client.clone(),
                    nickname: m.nickname.clone(),
                })
                .collect(),
        }
    }
}

/// A member as clients see it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct MemberView {
    pub client: String,
    pub nickname: String,
}

/// Who is in a session and who drives it, as clients see it.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct CrewView {
    /// Client id of the driver. None when nobody is present, and for the
    /// session that everyone shares, where anyone may drive.
    pub driver: Option<String>,
    pub driver_name: Option<String>,
    pub members: Vec<MemberView>,
}

/// One client's session.
#[derive(Clone)]
struct Session {
    /// What its client calls itself: "Living room".
    nickname: String,
    queue: Arc<RwLock<PlaylistQueue>>,
    last_used: DateTime<Utc>,
    crew: Crew,
}

/// A session as clients see it in their list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct SessionInfo {
    pub id: String,
    /// "Everyone", or "Living room's queue".
    pub name: String,
    pub items: usize,
    pub playing: bool,
    /// Clients that are in it now.
    #[serde(default)]
    pub present: usize,
    /// Nickname of whoever drives it now, if someone is present.
    #[serde(default)]
    pub driver_name: Option<String>,
}

/// A session as written to disk.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedSession {
    id: String,
    nickname: String,
    last_used: DateTime<Utc>,
    queue: SavedQueue,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct SavedSessions {
    version: u32,
    sessions: Vec<SavedSession>,
}

const SAVED_SESSIONS_VERSION: u32 = 1;

/// A client id as clients make them: 8 to 64 letters, digits, hyphens or
/// underscores. "everyone" is never one.
pub fn valid_client_id(id: &str) -> bool {
    (8..=64).contains(&id.len())
        && id != EVERYONE
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A nickname as kept: trimmed, without control characters, of a bounded
/// length, and "Someone" when nothing is left.
pub fn clean_nickname(nickname: &str) -> String {
    let cleaned: String = nickname
        .chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .chars()
        .take(NICKNAME_MOST)
        .collect();
    if cleaned.is_empty() {
        "Someone".to_string()
    } else {
        cleaned
    }
}

fn session_name(nickname: &str) -> String {
    format!("{nickname}'s queue")
}

/// Every client's session. The "Everyone" session is not in here: its queue
/// is the shared state's own.
#[derive(Default)]
pub struct Sessions {
    inner: RwLock<HashMap<String, Session>>,
}

impl Sessions {
    /// Opens a client's own session, or gives it a new nickname. `now`
    /// counts as a use.
    pub async fn open(&self, client: &str, nickname: &str, now: DateTime<Utc>) {
        let mut inner = self.inner.write().await;
        let session = inner.entry(client.to_string()).or_insert_with(|| Session {
            nickname: String::new(),
            queue: Arc::new(RwLock::new(PlaylistQueue::default())),
            last_used: now,
            crew: Crew::default(),
        });
        session.nickname = clean_nickname(nickname);
        session.last_used = now;
    }

    /// The queue of a client's session, if that session exists. `now`
    /// counts as a use.
    pub async fn queue(&self, id: &str, now: DateTime<Utc>) -> Option<Arc<RwLock<PlaylistQueue>>> {
        let mut inner = self.inner.write().await;
        let session = inner.get_mut(id)?;
        session.last_used = now;
        Some(session.queue.clone())
    }

    /// Every client's session, by name.
    pub async fn list(&self) -> Vec<SessionInfo> {
        let sessions: Vec<(String, Session)> = self
            .inner
            .read()
            .await
            .iter()
            .map(|(id, s)| (id.clone(), s.clone()))
            .collect();
        let mut out = Vec::with_capacity(sessions.len());
        let now = Utc::now();
        for (id, mut session) in sessions {
            session.crew.settle(now);
            let crew = session.crew.view();
            let queue = session.queue.read().await;
            out.push(SessionInfo {
                id,
                name: session_name(&session.nickname),
                items: queue.snapshot().len(),
                playing: queue.is_playing(),
                present: crew.members.len(),
                driver_name: crew.driver_name,
            });
        }
        out.sort_by(|a, b| {
            a.name
                .to_lowercase()
                .cmp(&b.name.to_lowercase())
                .then(a.id.cmp(&b.id))
        });
        out
    }

    /// A client says that it is in a session, and learns who else is and
    /// who drives. None for a session that does not exist.
    pub async fn present(
        &self,
        session: &str,
        client: &str,
        nickname: &str,
        now: DateTime<Utc>,
    ) -> Option<CrewView> {
        let mut inner = self.inner.write().await;
        // Being in one session means being in no other.
        for (id, other) in inner.iter_mut() {
            if id != session {
                other.crew.leave(client, now);
            }
        }
        let found = inner.get_mut(session)?;
        found.last_used = now;
        found.crew.present(client, &clean_nickname(nickname), now);
        Some(found.crew.view())
    }

    /// A client leaves every session it was in: it went to the queue that
    /// everyone shares.
    pub async fn leave_all(&self, client: &str, now: DateTime<Utc>) {
        for session in self.inner.write().await.values_mut() {
            session.crew.leave(client, now);
        }
    }

    /// Who is in a session and who drives it. None for a session that does
    /// not exist.
    pub async fn crew(&self, session: &str, now: DateTime<Utc>) -> Option<CrewView> {
        let mut inner = self.inner.write().await;
        let found = inner.get_mut(session)?;
        found.crew.settle(now);
        Some(found.crew.view())
    }

    /// Whether `client` may change a session's queue. None for a session
    /// that does not exist.
    pub async fn may_drive(&self, session: &str, client: &str, now: DateTime<Utc>) -> Option<bool> {
        let mut inner = self.inner.write().await;
        Some(inner.get_mut(session)?.crew.may_drive(client, now))
    }

    /// The driver gives the wheel to another member. None for a session
    /// that does not exist.
    pub async fn hand_off(
        &self,
        session: &str,
        from: &str,
        to: &str,
        now: DateTime<Utc>,
    ) -> Option<bool> {
        let mut inner = self.inner.write().await;
        Some(inner.get_mut(session)?.crew.hand_off(from, to, now))
    }

    /// Whether any client's queue is playing.
    pub async fn any_playing(&self) -> bool {
        let queues: Vec<Arc<RwLock<PlaylistQueue>>> = self
            .inner
            .read()
            .await
            .values()
            .map(|s| s.queue.clone())
            .collect();
        for queue in queues {
            if queue.read().await.is_playing() {
                return true;
            }
        }
        false
    }

    /// Sessions worth keeping across a restart: those with items.
    async fn to_saved(&self, now: DateTime<Utc>) -> SavedSessions {
        let sessions: Vec<(String, Session)> = self
            .inner
            .read()
            .await
            .iter()
            .map(|(id, s)| (id.clone(), s.clone()))
            .collect();
        let mut saved = Vec::new();
        for (id, session) in sessions {
            let queue = session.queue.read().await.to_saved(now);
            if !queue.is_empty() {
                saved.push(SavedSession {
                    id,
                    nickname: session.nickname,
                    last_used: session.last_used,
                    queue,
                });
            }
        }
        saved.sort_by(|a, b| a.id.cmp(&b.id));
        SavedSessions {
            version: SAVED_SESSIONS_VERSION,
            sessions: saved,
        }
    }

    /// Takes sessions from their saved form, leaving out those last used
    /// more than KEEP_DAYS before `now`. Each queue comes back paused.
    async fn restore(&self, saved: SavedSessions, now: DateTime<Utc>) -> usize {
        if saved.version != SAVED_SESSIONS_VERSION {
            return 0;
        }
        let mut inner = self.inner.write().await;
        let mut count = 0;
        for session in saved.sessions {
            if now - session.last_used > Duration::days(KEEP_DAYS) || !valid_client_id(&session.id)
            {
                continue;
            }
            let Some(queue) = PlaylistQueue::from_saved(session.queue) else {
                continue;
            };
            inner.insert(
                session.id,
                Session {
                    nickname: session.nickname,
                    queue: Arc::new(RwLock::new(queue)),
                    last_used: session.last_used,
                    crew: Crew::default(),
                },
            );
            count += 1;
        }
        count
    }
}

/// Where client sessions are kept: beside the database.
fn sessions_file(database: &Path) -> Option<PathBuf> {
    database.parent().map(|dir| dir.join("sessions.json"))
}

/// The queue that a request means: the "Everyone" queue without a session
/// or with its id, a client's queue by its id, and None for a session that
/// does not exist.
pub async fn queue_for(
    state: &AppState,
    session: Option<&str>,
) -> Option<Arc<RwLock<PlaylistQueue>>> {
    match session {
        None | Some(EVERYONE) | Some("") => Some(state.queue.clone()),
        Some(id) => state.sessions.queue(id, Utc::now()).await,
    }
}

/// Saves the queue that a request changed: the "Everyone" queue to its own
/// file, as before sessions existed, and client sessions to theirs.
pub async fn persist_for(state: &AppState, session: Option<&str>) {
    match session {
        None | Some(EVERYONE) | Some("") => state.persist_queue().await,
        Some(_) => persist(state).await,
    }
}

/// Writes every client session with items (temp file and rename). A failure
/// warns and nothing else.
pub async fn persist(state: &AppState) {
    let Some(path) = sessions_file(&state.config.app.resolved_database_path()) else {
        return;
    };
    let _one_at_a_time = state.queue_save_lock.lock().await;
    let saved = state.sessions.to_saved(Utc::now()).await;
    let Ok(json) = serde_json::to_vec(&saved) else {
        return;
    };
    let tmp = path.with_extension("json.tmp");
    if let Err(e) = tokio::fs::write(&tmp, &json).await {
        tracing::warn!("sessions not saved: {}", e);
        return;
    }
    if let Err(e) = tokio::fs::rename(&tmp, &path).await {
        tracing::warn!("sessions not saved: {}", e);
    }
}

/// Brings saved client sessions back at startup, each queue paused.
pub async fn load(state: &AppState) {
    let Some(path) = sessions_file(&state.config.app.resolved_database_path()) else {
        return;
    };
    let Ok(bytes) = tokio::fs::read(&path).await else {
        return;
    };
    let Ok(saved) = serde_json::from_slice::<SavedSessions>(&bytes) else {
        tracing::warn!("saved sessions unreadable: starting with none");
        return;
    };
    let count = state.sessions.restore(saved, Utc::now()).await;
    if count > 0 {
        tracing::info!("restored {} client session(s), each paused", count);
    }
}

/// While a client's queue plays, saves its position every
/// QUEUE_SAVE_EVERY, as the "Everyone" queue's saver does.
pub fn spawn_saver(state: &AppState) {
    let state = state.clone();
    tokio::spawn(async move {
        let mut tick = tokio::time::interval(crate::shared_state::QUEUE_SAVE_EVERY);
        loop {
            tick.tick().await;
            if state.sessions.any_playing().await {
                persist(&state).await;
            }
        }
    });
}

/// GET /api/sessions — "Everyone" first, then every client's session by
/// name.
pub async fn list_sessions(State(state): State<AppState>) -> Json<Vec<SessionInfo>> {
    let everyone = {
        let queue = state.queue.read().await;
        SessionInfo {
            id: EVERYONE.to_string(),
            name: "Everyone".to_string(),
            items: queue.snapshot().len(),
            playing: queue.is_playing(),
            present: 0,
            driver_name: None,
        }
    };
    let mut sessions = vec![everyone];
    sessions.extend(state.sessions.list().await);
    Json(sessions)
}

#[derive(Debug, Deserialize)]
pub struct OpenSessionRequest {
    /// The id that this client made for itself and keeps.
    pub client: String,
    /// What this client calls itself.
    #[serde(default)]
    pub nickname: String,
}

/// POST /api/sessions — opens the asking client's own session, or renames
/// it, and answers with the list.
pub async fn open_session(
    State(state): State<AppState>,
    Json(request): Json<OpenSessionRequest>,
) -> Result<Json<Vec<SessionInfo>>, StatusCode> {
    if !valid_client_id(&request.client) {
        return Err(StatusCode::BAD_REQUEST);
    }
    state
        .sessions
        .open(&request.client, &request.nickname, Utc::now())
        .await;
    Ok(list_sessions(State(state)).await)
}

#[derive(Debug, Deserialize)]
pub struct PresentRequest {
    pub client: String,
    #[serde(default)]
    pub nickname: String,
    /// The session that this client is in: its own id, another client's, or
    /// "everyone".
    pub session: String,
}

/// What a client learns when it says that it is present.
#[derive(Debug, Serialize)]
pub struct PresentResponse {
    #[serde(flatten)]
    pub crew: CrewView,
    /// Whether the asking client may change that session's queue.
    pub you_drive: bool,
    /// Every session, for the picker.
    pub sessions: Vec<SessionInfo>,
}

/// POST /api/sessions/present — a client says every few seconds which
/// session it is in. Its own session is opened if the server has lost it.
/// 404 for another client's session that does not exist.
pub async fn present(
    State(state): State<AppState>,
    Json(request): Json<PresentRequest>,
) -> Result<Json<PresentResponse>, StatusCode> {
    if !valid_client_id(&request.client) {
        return Err(StatusCode::BAD_REQUEST);
    }
    let now = Utc::now();
    let crew = if request.session == EVERYONE {
        state.sessions.leave_all(&request.client, now).await;
        CrewView::default()
    } else {
        if request.session == request.client {
            state
                .sessions
                .open(&request.client, &request.nickname, now)
                .await;
        }
        state
            .sessions
            .present(&request.session, &request.client, &request.nickname, now)
            .await
            .ok_or(StatusCode::NOT_FOUND)?
    };
    let you_drive = crew
        .driver
        .as_ref()
        .is_none_or(|driver| driver == &request.client);
    let Json(sessions) = list_sessions(State(state)).await;
    Ok(Json(PresentResponse {
        crew,
        you_drive,
        sessions,
    }))
}

#[derive(Debug, Deserialize)]
pub struct HandOffRequest {
    pub session: String,
    /// The driver who gives the wheel away.
    pub client: String,
    /// The member who gets it.
    pub to: String,
}

/// POST /api/sessions/handoff — the driver of a session lets another member
/// drive. 403 when the asking client does not drive or the other is not in
/// that session.
pub async fn hand_off(
    State(state): State<AppState>,
    Json(request): Json<HandOffRequest>,
) -> StatusCode {
    match state
        .sessions
        .hand_off(&request.session, &request.client, &request.to, Utc::now())
        .await
    {
        Some(true) => StatusCode::NO_CONTENT,
        Some(false) => StatusCode::FORBIDDEN,
        None => StatusCode::NOT_FOUND,
    }
}

/// Whether a request may change a queue (#120). The queue that everyone
/// shares is open to all, as it always was. A client's session is open to
/// its driver, and to anyone while nobody is present in it. A request that
/// names no client counts as the client that the session belongs to.
pub async fn may_change(
    state: &AppState,
    session: Option<&str>,
    client: Option<&str>,
) -> Result<(), StatusCode> {
    match session {
        None | Some(EVERYONE) | Some("") => Ok(()),
        Some(id) => match state
            .sessions
            .may_drive(id, client.unwrap_or(id), Utc::now())
            .await
        {
            Some(true) => Ok(()),
            Some(false) => Err(StatusCode::FORBIDDEN),
            None => Err(StatusCode::NOT_FOUND),
        },
    }
}

/// Who is in the session that a request means, for its queue answer.
pub async fn crew_for(state: &AppState, session: Option<&str>) -> CrewView {
    match session {
        None | Some(EVERYONE) | Some("") => CrewView::default(),
        Some(id) => state
            .sessions
            .crew(id, Utc::now())
            .await
            .unwrap_or_default(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::media::MediaItem;
    use crate::core::types::{MediaId, MediaType};

    fn item(name: &str) -> MediaItem {
        MediaItem::new(
            MediaId::new(name),
            PathBuf::from(format!("/lib/{name}.mkv")),
            Duration::seconds(600),
            MediaType::Video,
        )
    }

    #[test]
    fn test_client_ids_and_nicknames() {
        assert!(valid_client_id("web-m3k9x2-1a2b3c"));
        assert!(!valid_client_id("short"));
        assert!(!valid_client_id("everyone"));
        assert!(!valid_client_id("has space in it"));
        assert!(!valid_client_id("../../etc/passwd"));
        assert_eq!(clean_nickname("  Living room \n"), "Living room");
        assert_eq!(clean_nickname(""), "Someone");
        assert_eq!(clean_nickname(&"x".repeat(100)).len(), NICKNAME_MOST);
    }

    #[tokio::test]
    async fn test_each_client_has_its_own_queue() {
        let sessions = Sessions::default();
        let now = Utc::now();
        sessions.open("client-aaaa", "Living room", now).await;
        sessions.open("client-bbbb", "Laptop", now).await;

        let a = sessions.queue("client-aaaa", now).await.unwrap();
        let b = sessions.queue("client-bbbb", now).await.unwrap();
        a.write().await.enqueue(item("one"));
        a.write().await.start(now);
        assert_eq!(a.read().await.snapshot().len(), 1);
        assert!(b.read().await.snapshot().is_empty());
        assert!(sessions.queue("client-cccc", now).await.is_none());

        // Listed by name, with what each holds.
        let list = sessions.list().await;
        let names: Vec<&str> = list.iter().map(|s| s.name.as_str()).collect();
        assert_eq!(names, ["Laptop's queue", "Living room's queue"]);
        assert_eq!((list[1].items, list[1].playing), (1, true));
        assert!(sessions.any_playing().await);

        // Opening again renames and keeps the queue.
        sessions.open("client-aaaa", "Den", now).await;
        let list = sessions.list().await;
        assert_eq!(list[0].name, "Den's queue");
        assert_eq!(list[0].items, 1);
    }

    #[tokio::test]
    async fn test_sessions_with_items_survive_a_restart_for_thirty_days() {
        let now = Utc::now();
        let sessions = Sessions::default();
        sessions.open("client-aaaa", "Living room", now).await;
        sessions.open("client-bbbb", "Laptop", now).await;
        sessions
            .open("client-old1", "Attic", now - Duration::days(KEEP_DAYS + 1))
            .await;
        for id in ["client-aaaa", "client-old1"] {
            // queue() counts as a use, so set the attic's time back again.
            let queue = sessions.inner.read().await.get(id).unwrap().queue.clone();
            queue.write().await.enqueue(item(id));
        }
        sessions
            .inner
            .read()
            .await
            .get("client-aaaa")
            .unwrap()
            .queue
            .write()
            .await
            .start(now - Duration::seconds(30));

        // An empty session is not written at all.
        let saved = sessions.to_saved(now).await;
        let ids: Vec<&str> = saved.sessions.iter().map(|s| s.id.as_str()).collect();
        assert_eq!(ids, ["client-aaaa", "client-old1"]);

        let json = serde_json::to_vec(&saved).unwrap();
        let restarted = Sessions::default();
        let count = restarted
            .restore(serde_json::from_slice(&json).unwrap(), now)
            .await;
        // The attic was last used 31 days ago.
        assert_eq!(count, 1);
        let list = restarted.list().await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].name, "Living room's queue");
        // Paused, as every restored queue is.
        assert!(!list[0].playing);
        assert_eq!(list[0].items, 1);
    }

    #[test]
    fn test_first_to_come_drives_and_the_next_inherits() {
        let t0 = Utc::now();
        let mut crew = Crew::default();
        // Nobody present: anyone may change the queue.
        assert!(crew.may_drive("client-bbbb", t0));

        crew.present("client-aaaa", "Living room", t0);
        crew.present("client-bbbb", "Laptop", t0 + Duration::seconds(1));
        crew.present("client-cccc", "Phone", t0 + Duration::seconds(2));
        assert_eq!(crew.driver.as_deref(), Some("client-aaaa"));
        assert!(crew.may_drive("client-aaaa", t0 + Duration::seconds(3)));
        assert!(!crew.may_drive("client-bbbb", t0 + Duration::seconds(3)));

        // The driver stops saying that it is here. The others go on.
        let later = t0 + Duration::seconds(PRESENT_SECONDS + 5);
        crew.present("client-bbbb", "Laptop", later);
        crew.present("client-cccc", "Phone", later);
        assert_eq!(crew.driver.as_deref(), Some("client-bbbb"));
        assert_eq!(crew.view().driver_name.as_deref(), Some("Laptop"));

        // Back again, the first driver is one more member.
        crew.present("client-aaaa", "Living room", later);
        assert_eq!(crew.driver.as_deref(), Some("client-bbbb"));
        assert!(!crew.may_drive("client-aaaa", later));
    }

    #[test]
    fn test_hand_off_needs_the_driver_and_a_present_member() {
        let now = Utc::now();
        let mut crew = Crew::default();
        crew.present("client-aaaa", "Living room", now);
        crew.present("client-bbbb", "Laptop", now);
        // Not from a member who does not drive, and not to someone absent.
        assert!(!crew.hand_off("client-bbbb", "client-aaaa", now));
        assert!(!crew.hand_off("client-aaaa", "client-zzzz", now));
        assert!(crew.hand_off("client-aaaa", "client-bbbb", now));
        assert!(crew.may_drive("client-bbbb", now));
        assert!(!crew.may_drive("client-aaaa", now));
        // The new driver leaves: the wheel goes back to who is left.
        crew.leave("client-bbbb", now);
        assert_eq!(crew.driver.as_deref(), Some("client-aaaa"));
    }

    #[tokio::test]
    async fn test_a_client_is_in_one_session_at_a_time() {
        let sessions = Sessions::default();
        let now = Utc::now();
        sessions.open("client-aaaa", "Living room", now).await;
        sessions.open("client-bbbb", "Laptop", now).await;
        sessions
            .present("client-aaaa", "client-aaaa", "Living room", now)
            .await;
        sessions
            .present("client-bbbb", "client-bbbb", "Laptop", now)
            .await;

        // The laptop joins the living room's session and leaves its own.
        let crew = sessions
            .present("client-aaaa", "client-bbbb", "Laptop", now)
            .await
            .unwrap();
        assert_eq!(crew.driver.as_deref(), Some("client-aaaa"));
        assert_eq!(crew.members.len(), 2);
        assert_eq!(
            sessions
                .crew("client-bbbb", now)
                .await
                .unwrap()
                .members
                .len(),
            0
        );
        assert_eq!(
            sessions.may_drive("client-aaaa", "client-bbbb", now).await,
            Some(false)
        );
        assert_eq!(
            sessions.may_drive("client-aaaa", "client-aaaa", now).await,
            Some(true)
        );
        assert_eq!(
            sessions.may_drive("client-zzzz", "client-aaaa", now).await,
            None
        );

        let list = sessions.list().await;
        let living = list.iter().find(|s| s.id == "client-aaaa").unwrap();
        assert_eq!(living.present, 2);
        assert_eq!(living.driver_name.as_deref(), Some("Living room"));

        assert_eq!(
            sessions
                .hand_off("client-aaaa", "client-aaaa", "client-bbbb", now)
                .await,
            Some(true)
        );
        assert_eq!(
            sessions.may_drive("client-aaaa", "client-bbbb", now).await,
            Some(true)
        );

        // Going to the shared queue leaves every session.
        sessions.leave_all("client-bbbb", now).await;
        assert_eq!(
            sessions
                .crew("client-aaaa", now)
                .await
                .unwrap()
                .members
                .len(),
            1
        );
    }

    #[tokio::test]
    async fn test_another_version_restores_nothing() {
        let sessions = Sessions::default();
        let saved = SavedSessions {
            version: SAVED_SESSIONS_VERSION + 1,
            sessions: Vec::new(),
        };
        assert_eq!(sessions.restore(saved, Utc::now()).await, 0);
    }
}
