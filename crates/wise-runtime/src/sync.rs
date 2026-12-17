//! Pulls the user's own tasks from ClickUp or Trello into Wise issues. One way only: nothing is
//! written back to the boards. Credentials live in the OS keychain, travel only in request
//! headers, and are never put in a URL, a record, a notice or an error message.
use crate::Engine;
use chrono::Utc;
use serde_json::Value;
use std::time::Duration;
use uuid::Uuid;
use wise_domain::{BoardKind, RemoteTask, SyncCounts, SyncOutcome, Tick};

const CLICKUP_BASE: &str = "https://api.clickup.com";
const TRELLO_BASE: &str = "https://api.trello.com";
const TIMEOUT: Duration = Duration::from_secs(30);
/// ClickUp returns at most this many tasks per page.
const CLICKUP_PAGE: usize = 100;
const MAX_PAGES: usize = 20;
const MAX_BODY: u64 = 20 * 1024 * 1024;
const MAX_TITLE: usize = 300;
const MAX_DESCRIPTION: usize = 20_000;

/// Who the credentials belong to and what they can be narrowed to (workspaces or boards).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: String,
    pub choices: Vec<(String, String)>,
}

fn text<'a>(value: &'a Value, key: &str) -> &'a str {
    value[key].as_str().unwrap_or_default()
}

fn clean_title(raw: &str) -> String {
    let one_line: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let title: String = one_line
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_TITLE)
        .collect();
    if title.is_empty() {
        "(untitled)".into()
    } else {
        title
    }
}

fn clean_description(raw: &str) -> String {
    raw.chars().take(MAX_DESCRIPTION).collect()
}

pub fn clickup_user(json: &str) -> Result<(i64, String), String> {
    let v: Value = serde_json::from_str(json).map_err(|_| "ClickUp sent an unreadable reply")?;
    let user = &v["user"];
    let id = user["id"]
        .as_i64()
        .ok_or("ClickUp did not say who this token belongs to")?;
    Ok((id, text(user, "username").to_owned()))
}

pub fn clickup_teams(json: &str) -> Vec<(String, String)> {
    let v: Value = serde_json::from_str(json).unwrap_or_default();
    v["teams"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            Some((
                t["id"]
                    .as_str()
                    .map(str::to_owned)
                    .or_else(|| t["id"].as_i64().map(|n| n.to_string()))?,
                text(t, "name").to_owned(),
            ))
        })
        .collect()
}

/// The tasks of one page that are assigned to `me` (checked here too, whatever the server filtered),
/// the raw task count of the page, and whether ClickUp says it was the last page.
pub fn clickup_tasks(json: &str, me: i64) -> Result<(Vec<RemoteTask>, usize, bool), String> {
    let v: Value = serde_json::from_str(json).map_err(|_| "ClickUp sent an unreadable reply")?;
    let all = v["tasks"].as_array().ok_or("ClickUp sent no task list")?;
    let mine = all
        .iter()
        .filter(|t| {
            t["assignees"]
                .as_array()
                .into_iter()
                .flatten()
                .any(|a| a["id"].as_i64() == Some(me))
        })
        .filter_map(|t| {
            let description = ["markdown_description", "description", "text_content"]
                .iter()
                .map(|k| text(t, k))
                .find(|d| !d.trim().is_empty())
                .unwrap_or_default();
            Some(RemoteTask {
                id: t["id"].as_str()?.to_owned(),
                title: clean_title(text(t, "name")),
                description: clean_description(description),
                url: text(t, "url").to_owned(),
                parent: t["parent"]
                    .as_str()
                    .filter(|p| !p.is_empty())
                    .map(str::to_owned),
            })
        })
        .collect();
    Ok((mine, all.len(), v["last_page"].as_bool().unwrap_or(false)))
}

pub fn trello_member(json: &str) -> Result<String, String> {
    let v: Value = serde_json::from_str(json).map_err(|_| "Trello sent an unreadable reply")?;
    let name = [text(&v, "fullName"), text(&v, "username")]
        .into_iter()
        .find(|n| !n.is_empty())
        .ok_or("Trello did not say who this token belongs to")?;
    Ok(name.to_owned())
}

pub fn trello_boards(json: &str) -> Vec<(String, String)> {
    let v: Value = serde_json::from_str(json).unwrap_or_default();
    v.as_array()
        .into_iter()
        .flatten()
        .filter(|b| b["closed"].as_bool() != Some(true))
        .filter_map(|b| Some((b["id"].as_str()?.to_owned(), text(b, "name").to_owned())))
        .collect()
}

/// Open cards the member is on, optionally limited to one board.
pub fn trello_cards(json: &str, board: &str) -> Result<Vec<RemoteTask>, String> {
    let v: Value = serde_json::from_str(json).map_err(|_| "Trello sent an unreadable reply")?;
    let cards = v.as_array().ok_or("Trello sent no card list")?;
    Ok(cards
        .iter()
        .filter(|c| c["closed"].as_bool() != Some(true))
        .filter(|c| board.is_empty() || text(c, "idBoard") == board)
        .filter_map(|c| {
            let url = [text(c, "shortUrl"), text(c, "url")]
                .into_iter()
                .find(|u| !u.is_empty())
                .unwrap_or_default();
            Some(RemoteTask {
                id: c["id"].as_str()?.to_owned(),
                title: clean_title(text(c, "name")),
                description: clean_description(text(c, "desc")),
                url: url.to_owned(),
                parent: None,
            })
        })
        .collect())
}

fn describe(kind: BoardKind, e: ureq::Error) -> String {
    let who = kind.label();
    match e {
        ureq::Error::StatusCode(401 | 403) => {
            format!("{who} rejected the credentials. Create a new token and connect again.")
        }
        ureq::Error::StatusCode(404) => format!("{who} could not find that workspace or board."),
        ureq::Error::StatusCode(429) => {
            format!("{who} is rate limiting requests. Try again in a minute.")
        }
        ureq::Error::StatusCode(code) => format!("{who} answered with an error (HTTP {code})."),
        ureq::Error::Timeout(_) => format!("{who} did not answer in time."),
        // Other errors can name the host but never carry the credentials we send in headers.
        other => format!("Cannot reach {who}: {other}"),
    }
}

/// One GET with the credentials in a header; run on a blocking thread.
async fn get(kind: BoardKind, url: String, authorization: String) -> Result<String, String> {
    tokio::task::spawn_blocking(move || {
        let agent: ureq::Agent = ureq::Agent::config_builder()
            .timeout_global(Some(TIMEOUT))
            .build()
            .into();
        let mut response = agent
            .get(&url)
            .header("Authorization", &authorization)
            .header("Accept", "application/json")
            .call()
            .map_err(|e| describe(kind, e))?;
        response
            .body_mut()
            .with_config()
            .limit(MAX_BODY)
            .read_to_string()
            .map_err(|e| describe(kind, e))
    })
    .await
    .map_err(|e| e.to_string())?
}

/// ClickUp takes the personal token as the whole header value; Trello takes key and token as an
/// OAuth header. Anything that could break out of a header is refused.
fn authorization(kind: BoardKind, secret: &str) -> Result<String, String> {
    match kind {
        BoardKind::ClickUp => {
            let token = secret.trim();
            let ok = !token.is_empty()
                && token
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'));
            if ok {
                Ok(token.to_owned())
            } else {
                Err("That does not look like a ClickUp personal token (it starts with pk_)".into())
            }
        }
        BoardKind::Trello => {
            let (key, token) = secret
                .split_once(':')
                .ok_or("Trello needs both the API key and the token")?;
            let (key, token) = (key.trim(), token.trim());
            let ok = |s: &str| !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric());
            if ok(key) && ok(token) {
                Ok(format!(
                    "OAuth oauth_consumer_key=\"{key}\", oauth_token=\"{token}\""
                ))
            } else {
                Err("The Trello key and token may only contain letters and digits".into())
            }
        }
    }
}

fn base(kind: BoardKind) -> &'static str {
    match kind {
        BoardKind::ClickUp => CLICKUP_BASE,
        BoardKind::Trello => TRELLO_BASE,
    }
}

/// Checks the credentials by asking who they belong to, and lists what the sync can be narrowed to.
pub async fn account(base: &str, kind: BoardKind, secret: &str) -> Result<Account, String> {
    let auth = authorization(kind, secret)?;
    match kind {
        BoardKind::ClickUp => {
            let (_, name) =
                clickup_user(&get(kind, format!("{base}/api/v2/user"), auth.clone()).await?)?;
            let teams = clickup_teams(&get(kind, format!("{base}/api/v2/team"), auth).await?);
            Ok(Account {
                name,
                choices: teams,
            })
        }
        BoardKind::Trello => {
            let name =
                trello_member(&get(kind, format!("{base}/1/members/me"), auth.clone()).await?)?;
            let boards = trello_boards(
                &get(
                    kind,
                    format!("{base}/1/members/me/boards?fields=name,closed"),
                    auth,
                )
                .await?,
            );
            Ok(Account {
                name,
                choices: boards,
            })
        }
    }
}

/// The user's own tasks, and whether the safety limit cut the list short.
pub async fn fetch_tasks(
    base: &str,
    kind: BoardKind,
    secret: &str,
    scope: &str,
) -> Result<(Vec<RemoteTask>, bool), String> {
    let auth = authorization(kind, secret)?;
    match kind {
        BoardKind::ClickUp => {
            let (me, _) =
                clickup_user(&get(kind, format!("{base}/api/v2/user"), auth.clone()).await?)?;
            let team = if scope.is_empty() {
                clickup_teams(&get(kind, format!("{base}/api/v2/team"), auth.clone()).await?)
                    .into_iter()
                    .next()
                    .map(|t| t.0)
                    .ok_or("This ClickUp account has no workspace")?
            } else {
                scope.to_owned()
            };
            let mut tasks = vec![];
            for page in 0..MAX_PAGES {
                let url = format!(
                    "{base}/api/v2/team/{team}/task?assignees%5B%5D={me}&subtasks=true&include_closed=false&page={page}"
                );
                let (mine, raw, last) = clickup_tasks(&get(kind, url, auth.clone()).await?, me)?;
                tasks.extend(mine);
                if last || raw < CLICKUP_PAGE {
                    return Ok((tasks, false));
                }
            }
            Ok((tasks, true))
        }
        BoardKind::Trello => {
            let url = format!(
                "{base}/1/members/me/cards?filter=open&fields=name,desc,shortUrl,url,idBoard,closed"
            );
            Ok((trello_cards(&get(kind, url, auth).await?, scope)?, false))
        }
    }
}

/// The OS keychain (Secret Service on Linux). Without one the credentials are not kept at all.
mod secrets {
    use super::BoardKind;

    fn attributes(kind: BoardKind) -> [(&'static str, &'static str); 3] {
        [
            ("application", "wise"),
            // Tests use their own entry so they can never touch a real token.
            (
                "purpose",
                if cfg!(test) {
                    "task-sync-selftest"
                } else {
                    "task-sync"
                },
            ),
            ("service", kind.label()),
        ]
    }

    fn unavailable(e: impl std::fmt::Display) -> String {
        format!(
            "The system keychain is not available ({e}). Wise keeps these tokens only in the \
             keychain, so unlock or install one (for example GNOME Keyring) and try again."
        )
    }

    pub async fn save(kind: BoardKind, secret: &str) -> Result<(), String> {
        let keyring = oo7::Keyring::new().await.map_err(unavailable)?;
        keyring
            .create_item(
                &format!("Wise: {} task sync", kind.label()),
                &attributes(kind),
                secret,
                true,
            )
            .await
            .map_err(unavailable)
    }

    pub async fn load(kind: BoardKind) -> Result<Option<String>, String> {
        let keyring = oo7::Keyring::new().await.map_err(unavailable)?;
        let items = keyring
            .search_items(&attributes(kind))
            .await
            .map_err(unavailable)?;
        let Some(item) = items.first() else {
            return Ok(None);
        };
        let secret = item.secret().await.map_err(unavailable)?;
        Ok(Some(
            String::from_utf8_lossy(secret.as_bytes()).into_owned(),
        ))
    }

    pub async fn delete(kind: BoardKind) -> Result<(), String> {
        let keyring = oo7::Keyring::new().await.map_err(unavailable)?;
        keyring.delete(&attributes(kind)).await.map_err(unavailable)
    }
}

/// Verifies the credentials against the board service, then keeps them in the keychain.
pub async fn connect(kind: BoardKind, secret: String) -> Result<Account, String> {
    let account = account(base(kind), kind, &secret).await?;
    secrets::save(kind, secret.trim()).await?;
    Ok(account)
}

/// Re-checks the stored credentials.
pub async fn stored_account(kind: BoardKind) -> Result<Account, String> {
    let secret = secrets::load(kind)
        .await?
        .ok_or("Not connected yet: enter your credentials first")?;
    account(base(kind), kind, &secret).await
}

pub async fn is_connected(kind: BoardKind) -> bool {
    matches!(secrets::load(kind).await, Ok(Some(_)))
}

pub async fn disconnect(kind: BoardKind) -> Result<(), String> {
    secrets::delete(kind).await
}

impl Engine {
    /// Pulls the user's tasks now. One sync per connection at a time; `scheduled` syncs also leave
    /// an Inbox notice, manual ones only when they fail.
    pub async fn sync_board(&self, id: Uuid, scheduled: bool) -> Result<SyncCounts, String> {
        if !self.0.syncing.lock().map_err(|e| e.to_string())?.insert(id) {
            return Err("A sync for this board is already running".into());
        }
        let result = self.sync_inner(id, scheduled).await;
        if let Ok(mut running) = self.0.syncing.lock() {
            running.remove(&id);
        }
        result
    }

    async fn sync_inner(&self, id: Uuid, scheduled: bool) -> Result<SyncCounts, String> {
        let board = self
            .snapshot()
            .await
            .map_err(|e| e.0)?
            .boards
            .into_iter()
            .find(|b| b.id == id)
            .ok_or("This connection no longer exists")?;
        let kind = board.kind;
        let pulled = async {
            let secret = secrets::load(kind)
                .await?
                .ok_or("Not connected yet: enter your credentials first")?;
            let (tasks, cut) = fetch_tasks(base(kind), kind, &secret, &board.scope).await?;
            let counts = self
                .db(move |s| s.apply_sync(id, &tasks))
                .await
                .map_err(|e| e.0)?;
            Ok::<_, String>((counts, cut))
        }
        .await;
        let (ok, message) = match &pulled {
            Ok((counts, cut)) => (
                true,
                format!(
                    "{counts}{}",
                    if *cut {
                        " (stopped at the safety limit)"
                    } else {
                        ""
                    }
                ),
            ),
            Err(e) => (false, e.clone()),
        };
        let outcome = SyncOutcome {
            at: Utc::now(),
            ok,
            message: message.clone(),
        };
        let notice = (scheduled || !ok).then(|| {
            if ok {
                format!("{kind} sync: {message}")
            } else {
                format!("{kind} sync failed: {message}")
            }
        });
        let _ = self
            .db(move |s| {
                s.record_sync(id, outcome)?;
                match notice {
                    Some(text) => s.notice(text),
                    None => Ok(()),
                }
            })
            .await;
        pulled.map(|(counts, _)| counts)
    }

    /// Starts the daily syncs that are due. A sync that was due while Wise was off is reported,
    /// never run late; "Sync now" covers it.
    pub async fn tick_boards(&self) -> Result<(), crate::Error> {
        let now = Utc::now();
        for mut board in self.snapshot().await?.boards {
            let verdict = board.tick(now);
            if verdict == Tick::Idle {
                continue;
            }
            let (id, kind, saved) = (board.id, board.kind, board.clone());
            self.db(move |s| s.put("board", saved.id, &saved)).await?;
            if verdict == Tick::Missed {
                self.db(move |s| {
                    s.notice(format!(
                        "Missed the scheduled {kind} sync while Wise was not running. \
                         Press Sync now to catch up."
                    ))
                })
                .await?;
            } else {
                let engine = self.clone();
                self.0.runtime.spawn(async move {
                    let _ = engine.sync_board(id, true).await;
                });
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn clickup_parsers_read_the_documented_shapes() {
        assert_eq!(
            clickup_user(r#"{"user":{"id":123,"username":"john.doe"}}"#).unwrap(),
            (123, "john.doe".into())
        );
        assert!(clickup_user(r#"{"err":"Token invalid"}"#).is_err());
        let teams = clickup_teams(
            r#"{"teams":[{"id":"1234","name":"My Workspace"},{"id":55,"name":"Num"}]}"#,
        );
        assert_eq!(
            teams,
            [
                ("1234".into(), "My Workspace".into()),
                ("55".into(), "Num".into())
            ]
        );
    }

    #[test]
    fn clickup_tasks_keep_only_the_users_own_and_prefer_markdown() {
        let json = r#"{"tasks":[
          {"id":"a","name":"Mine\nwith newline","markdown_description":"**md**","description":"plain",
           "url":"https://app.clickup.com/t/a","assignees":[{"id":1},{"id":123}]},
          {"id":"b","name":"Someone else's","assignees":[{"id":9}]},
          {"id":"c","name":"  ","description":"d","assignees":[{"id":123}]},
          {"name":"no id","assignees":[{"id":123}]}
        ],"last_page":true}"#;
        let (tasks, raw, last) = clickup_tasks(json, 123).unwrap();
        assert_eq!((raw, last), (4, true));
        assert_eq!(tasks.len(), 2);
        assert_eq!(tasks[0].title, "Mine with newline");
        assert_eq!(tasks[0].description, "**md**");
        assert_eq!(tasks[1].title, "(untitled)");
        assert_eq!(
            tasks[1].description, "d",
            "falls back when markdown is empty"
        );
        assert!(clickup_tasks("not json", 1).is_err());
    }

    #[test]
    fn clickup_subtasks_keep_their_parent_id_and_top_level_tasks_have_none() {
        let json = r#"{"tasks":[
            {"id":"s1","name":"Sub","parent":"p1","assignees":[{"id":7}],"url":"u"},
            {"id":"t1","name":"Top","parent":null,"assignees":[{"id":7}],"url":"u"},
            {"id":"t2","name":"Blank","parent":"","assignees":[{"id":7}],"url":"u"},
            {"id":"s2","name":"Not mine","parent":"p1","assignees":[{"id":8}],"url":"u"}
        ],"last_page":true}"#;
        let (mine, raw, _) = clickup_tasks(json, 7).unwrap();
        let parents: Vec<_> = mine
            .iter()
            .map(|t| (t.id.as_str(), t.parent.as_deref()))
            .collect();
        assert_eq!(parents, [("s1", Some("p1")), ("t1", None), ("t2", None)]);
        assert_eq!(raw, 4);
    }

    #[test]
    fn trello_parsers_skip_closed_and_filter_by_board() {
        assert_eq!(
            trello_member(r#"{"fullName":"Ada L","username":"ada"}"#).unwrap(),
            "Ada L"
        );
        assert_eq!(trello_member(r#"{"username":"ada"}"#).unwrap(), "ada");
        assert!(trello_member("{}").is_err());
        let boards = trello_boards(
            r#"[{"id":"b1","name":"One","closed":false},{"id":"b2","name":"Old","closed":true}]"#,
        );
        assert_eq!(boards, [("b1".into(), "One".into())]);
        let cards = r#"[
          {"id":"1","name":"A","desc":"d","shortUrl":"https://trello.com/c/1","idBoard":"b1","closed":false},
          {"id":"2","name":"Archived","idBoard":"b1","closed":true},
          {"id":"3","name":"Other board","idBoard":"b2"}]"#;
        assert_eq!(trello_cards(cards, "").unwrap().len(), 2);
        let one = trello_cards(cards, "b1").unwrap();
        assert_eq!(
            (one.len(), one[0].url.as_str()),
            (1, "https://trello.com/c/1")
        );
    }

    #[test]
    fn credentials_that_could_break_a_header_are_refused() {
        assert_eq!(
            authorization(BoardKind::ClickUp, " pk_123_abc ").unwrap(),
            "pk_123_abc"
        );
        assert!(authorization(BoardKind::ClickUp, "pk_1\r\nX: y").is_err());
        assert!(authorization(BoardKind::ClickUp, "").is_err());
        assert_eq!(
            authorization(BoardKind::Trello, "key1:tok2").unwrap(),
            r#"OAuth oauth_consumer_key="key1", oauth_token="tok2""#
        );
        assert!(authorization(BoardKind::Trello, "onlykey").is_err());
        assert!(authorization(BoardKind::Trello, r#"k":x:t"#).is_err());
    }

    /// A one-thread HTTP stub: answers each request from `routes` and records what it was sent.
    fn stub(routes: Vec<(&'static str, String)>) -> (String, std::sync::mpsc::Receiver<String>) {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let address = format!("http://{}", listener.local_addr().unwrap());
        let (tx, rx) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { break };
                let mut buffer = [0u8; 8192];
                let n = stream.read(&mut buffer).unwrap_or(0);
                let request = String::from_utf8_lossy(&buffer[..n]).into_owned();
                let line = request.lines().next().unwrap_or_default().to_owned();
                let body = routes
                    .iter()
                    .find(|(prefix, _)| line.contains(prefix))
                    .map(|(_, b)| b.clone());
                let _ = tx.send(request);
                let reply = match body {
                    Some(b) => format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{b}",
                        b.len()
                    ),
                    None => "HTTP/1.1 401 Unauthorized\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into(),
                };
                let _ = stream.write_all(reply.as_bytes());
            }
        });
        (address, rx)
    }

    #[tokio::test]
    async fn clickup_fetch_sends_the_raw_token_in_a_header_and_returns_only_my_tasks() {
        let (base, seen) = stub(vec![
            ("/api/v2/user", r#"{"user":{"id":7,"username":"me"}}"#.into()),
            ("/api/v2/team/42/task", r#"{"tasks":[{"id":"t1","name":"Mine","assignees":[{"id":7}]},{"id":"t2","name":"Theirs","assignees":[{"id":8}]}],"last_page":true}"#.into()),
        ]);
        let (tasks, cut) = fetch_tasks(&base, BoardKind::ClickUp, "pk_secret_1", "42")
            .await
            .unwrap();
        assert!(!cut);
        assert_eq!(
            tasks.iter().map(|t| t.id.as_str()).collect::<Vec<_>>(),
            ["t1"]
        );
        let requests: Vec<String> = seen.try_iter().collect();
        assert_eq!(requests.len(), 2);
        for r in &requests {
            let lower = r.to_lowercase();
            assert!(lower.contains("authorization: pk_secret_1"), "{r}");
            assert!(
                !r.lines().next().unwrap().contains("pk_secret_1"),
                "token never in the URL"
            );
        }
        let task_url = requests[1].lines().next().unwrap();
        assert!(
            task_url.contains("assignees%5B%5D=7") && task_url.contains("page=0"),
            "{task_url}"
        );
    }

    #[tokio::test]
    async fn trello_fetch_uses_the_oauth_header_not_the_query_string() {
        let (base, seen) = stub(vec![(
            "/1/members/me/cards",
            r#"[{"id":"c1","name":"Card","idBoard":"b1"}]"#.into(),
        )]);
        let (tasks, _) = fetch_tasks(&base, BoardKind::Trello, "KEY123:TOK456", "")
            .await
            .unwrap();
        assert_eq!(tasks.len(), 1);
        let request = seen.recv().unwrap();
        let first = request.lines().next().unwrap();
        assert!(
            !first.contains("KEY123") && !first.contains("TOK456"),
            "{first}"
        );
        assert!(
            request.contains("oauth_consumer_key=\"KEY123\""),
            "{request}"
        );
        assert!(request.contains("oauth_token=\"TOK456\""), "{request}");
    }

    #[tokio::test]
    async fn a_rejected_token_gives_a_plain_message_without_the_token() {
        let (base, _seen) = stub(vec![]);
        let err = account(&base, BoardKind::ClickUp, "pk_wrongtoken")
            .await
            .unwrap_err();
        assert!(err.contains("rejected the credentials"), "{err}");
        assert!(!err.contains("pk_wrongtoken"), "{err}");
    }

    #[tokio::test]
    async fn clickup_pagination_stops_on_a_short_page_and_at_the_safety_limit() {
        let full: String = (0..CLICKUP_PAGE)
            .map(|i| format!(r#"{{"id":"t{i}","name":"T","assignees":[{{"id":7}}]}}"#))
            .collect::<Vec<_>>()
            .join(",");
        let (base, seen) = stub(vec![
            (
                "/api/v2/user",
                r#"{"user":{"id":7,"username":"me"}}"#.into(),
            ),
            ("/task", format!(r#"{{"tasks":[{full}]}}"#)),
        ]);
        let (tasks, cut) = fetch_tasks(&base, BoardKind::ClickUp, "pk_x", "1")
            .await
            .unwrap();
        assert!(cut, "endless full pages end at the limit");
        assert_eq!(tasks.len(), MAX_PAGES * CLICKUP_PAGE);
        assert_eq!(seen.try_iter().count(), 1 + MAX_PAGES);
    }

    #[tokio::test]
    async fn a_daily_sync_missed_while_wise_was_off_is_reported_and_never_run() {
        let tmp = tempfile::tempdir().unwrap();
        let engine =
            Engine::open(tmp.path().to_path_buf(), tokio::runtime::Handle::current()).unwrap();
        engine
            .execute(wise_domain::Command::CreateProject {
                name: "Marketing".into(),
                description: String::new(),
                color: String::new(),
            })
            .await
            .unwrap();
        let project = engine.snapshot().await.unwrap().projects[0].id;
        let board = wise_domain::BoardConnection {
            id: Uuid::new_v4(),
            kind: BoardKind::Trello,
            project_id: project,
            scope: String::new(),
            daily_minutes: Some(540),
            enabled: true,
            next_at: None,
            last: None,
        };
        engine
            .execute(wise_domain::Command::SaveBoard(board))
            .await
            .unwrap();
        let mut saved = engine.snapshot().await.unwrap().boards.remove(0);
        saved.next_at = Some(Utc::now() - chrono::Duration::days(2));
        engine
            .db(move |s| s.put("board", saved.id, &saved))
            .await
            .unwrap();

        engine.tick_boards().await.unwrap();

        let snapshot = engine.snapshot().await.unwrap();
        assert!(
            snapshot
                .notices
                .iter()
                .any(|n| n.text.contains("Missed the scheduled Trello sync"))
        );
        assert!(
            snapshot.boards[0].next_at.unwrap() > Utc::now(),
            "next one is in the future"
        );
        assert!(
            snapshot.boards[0].last.is_none() && snapshot.issues.is_empty(),
            "no catch-up sync ran"
        );
        engine.tick_boards().await.unwrap();
        assert_eq!(
            engine.snapshot().await.unwrap().notices.len(),
            1,
            "reported once"
        );
        engine.shutdown().await.unwrap();
    }

    /// Needs a running, unlocked Secret Service, so it only runs on request:
    /// `cargo test -p wise-runtime --lib keychain -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn keychain_round_trip_saves_replaces_loads_and_deletes() {
        let kind = BoardKind::Trello;
        let _ = secrets::delete(kind).await;
        assert_eq!(secrets::load(kind).await.unwrap(), None);
        secrets::save(kind, "KEY:first").await.unwrap();
        secrets::save(kind, "KEY:second").await.unwrap();
        assert_eq!(
            secrets::load(kind).await.unwrap().as_deref(),
            Some("KEY:second"),
            "replaced, not duplicated"
        );
        secrets::delete(kind).await.unwrap();
        assert_eq!(secrets::load(kind).await.unwrap(), None);
    }
}
