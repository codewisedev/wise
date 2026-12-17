//! ACP v1 stdio transport. The agent owns tools; this client advertises no file/terminal APIs.
use crate::{AbortOnDrop, Engine, ProcessGuard, error, provider, read_output};
use serde_json::{Value, json};
use std::time::Duration;
use tokio::{
    io::AsyncWriteExt,
    process::ChildStdin,
    sync::{mpsc, watch},
};
use uuid::Uuid;
use wise_domain::*;

struct Connection<'a> {
    engine: &'a Engine,
    run: &'a mut Run,
    input: ChildStdin,
    output: mpsc::Receiver<(bool, String)>,
    cancel: &'a mut watch::Receiver<bool>,
}
impl Connection<'_> {
    async fn send(&mut self, message: Value) -> Result<()> {
        let mut bytes = serde_json::to_vec(&message).map_err(error)?;
        bytes.push(b'\n');
        if *self.cancel.borrow() {
            return Err(Error("ACP request cancelled".into()));
        }
        tokio::select! {biased;
            _=self.cancel.changed()=>Err(Error("ACP request cancelled".into())),
            result=tokio::time::timeout(Duration::from_secs(10),async {self.input.write_all(&bytes).await?;self.input.flush().await})=>{
                result.map_err(|_|Error("ACP input write timed out".into()))??;Ok(())
            }
        }
    }

    async fn request(&mut self, id: u64, method: &str, params: Value) -> Result<Value> {
        self.send(json!({"jsonrpc":"2.0","id":id,"method":method,"params":params}))
            .await?;
        loop {
            let event = tokio::select! {biased;_=self.cancel.changed()=>return Err(Error("ACP request cancelled".into())),event=self.output.recv()=>event};
            let (stderr, line) = event
                .ok_or_else(|| Error("ACP agent closed its output before responding".into()))?;
            if stderr {
                self.engine.emit(self.run.id, "stderr", &line).await?;
                continue;
            }
            let message: Value = serde_json::from_str(&line)
                .map_err(|e| Error(format!("Malformed ACP JSON: {e}")))?;
            if message["id"].as_u64() == Some(id) && message.get("method").is_none() {
                if let Some(error) = message.get("error") {
                    return Err(Error(format!(
                        "ACP {method}: {}",
                        provider::redact(&error.to_string())
                    )));
                }
                return message
                    .get("result")
                    .cloned()
                    .ok_or_else(|| Error("ACP response has no result".into()));
            }
            match message["method"].as_str() {
                Some("session/update") => {
                    let update = &message["params"]["update"];
                    let session = message["params"]["sessionId"].as_str();
                    if self
                        .run
                        .session_id
                        .as_deref()
                        .is_some_and(|id| Some(id) != session)
                    {
                        return Err(Error("ACP update referenced another session".into()));
                    }
                    let kind = update["sessionUpdate"].as_str().unwrap_or("acp");
                    let text = update["content"]["text"]
                        .as_str()
                        .map(str::to_owned)
                        .unwrap_or_else(|| update.to_string());
                    self.engine.emit(self.run.id, kind, &text).await?;
                }
                Some("session/request_permission") => {
                    if self.run.session_id.as_deref() != message["params"]["sessionId"].as_str() {
                        return Err(Error("ACP permission referenced another session".into()));
                    }
                    let options = message["params"]["options"]
                        .as_array()
                        .ok_or_else(|| Error("ACP permission options missing".into()))?
                        .iter()
                        .map(|option| {
                            Ok(PermissionOption {
                                id: option["optionId"]
                                    .as_str()
                                    .ok_or_else(|| Error("ACP option ID missing".into()))?
                                    .into(),
                                name: option["name"].as_str().unwrap_or("Permission").into(),
                                kind: option["kind"].as_str().unwrap_or("unknown").into(),
                            })
                        })
                        .collect::<Result<Vec<_>>>()?;
                    let details = provider::redact(
                        &serde_json::to_string_pretty(&message["params"]["toolCall"])
                            .map_err(error)?,
                    );
                    let mut details = details.chars().take(20_000).collect::<String>();
                    if details.len() < message["params"]["toolCall"].to_string().len() {
                        details.push_str("\n[Details truncated]");
                    }
                    let request = PermissionRequest {
                        id: Uuid::new_v4(),
                        run_id: self.run.id,
                        title: provider::redact(
                            message["params"]["toolCall"]["title"]
                                .as_str()
                                .unwrap_or("Agent requests tool permission"),
                        ),
                        details,
                        options,
                    };
                    let id = request.id;
                    let (sender, receiver) = tokio::sync::oneshot::channel();
                    self.engine
                        .0
                        .approvals
                        .lock()
                        .map_err(error)?
                        .insert(id, sender);
                    let store_result = self
                        .engine
                        .db(move |s| s.put("permission", id, &request))
                        .await;
                    if let Err(e) = store_result {
                        self.engine.0.approvals.lock().map_err(error)?.remove(&id);
                        return Err(e);
                    }
                    self.engine
                        .emit(
                            self.run.id,
                            "permission",
                            "Waiting for an explicit decision in Runs & review",
                        )
                        .await?;
                    let option = tokio::select! {biased;_=self.cancel.changed()=>None,result=receiver=>result.unwrap_or(None)};
                    self.engine.0.approvals.lock().map_err(error)?.remove(&id);
                    self.engine.db(move |s| s.remove("permission", id)).await?;
                    let outcome = match option {
                        Some(id) => json!({"outcome":"selected","optionId":id}),
                        None => json!({"outcome":"cancelled"}),
                    };
                    self.send(
                        json!({"jsonrpc":"2.0","id":message["id"],"result":{"outcome":outcome}}),
                    )
                    .await?;
                    if *self.cancel.borrow() {
                        return Err(Error("ACP permission cancelled".into()));
                    }
                }
                Some(_) => {
                    if message.get("id").is_some() {
                        self.send(json!({"jsonrpc":"2.0","id":message["id"],"error":{"code":-32601,"message":"Client capability not supported"}})).await?;
                    }
                }
                None => return Err(Error("Unexpected ACP response ID".into())),
            }
        }
    }
}
impl Engine {
    pub(crate) async fn perform_acp(
        &self,
        run: &mut Run,
        agent: &Agent,
        cancel: &mut watch::Receiver<bool>,
    ) -> Result<RunState> {
        let mut command = provider::invocation(agent, None)?;
        command.current_dir(run.workdir.as_ref().unwrap_or(&run.worktree));
        let mut child = command
            .spawn()
            .map_err(|e| Error(format!("Cannot launch ACP agent: {e}")))?;
        let mut guard = ProcessGuard::new(
            child
                .id()
                .ok_or_else(|| Error("Missing ACP process ID".into()))?,
        );
        let input = child
            .stdin
            .take()
            .ok_or_else(|| Error("Missing ACP stdin".into()))?;
        let stdout = child
            .stdout
            .take()
            .ok_or_else(|| Error("Missing ACP stdout".into()))?;
        let stderr = child
            .stderr
            .take()
            .ok_or_else(|| Error("Missing ACP stderr".into()))?;
        let (tx, rx) = mpsc::channel(128);
        let readers = [
            AbortOnDrop(tokio::spawn(read_output(stdout, false, tx.clone()))),
            AbortOnDrop(tokio::spawn(read_output(stderr, true, tx.clone()))),
        ];
        drop(tx);
        let mut connection = Connection {
            engine: self,
            run,
            input,
            output: rx,
            cancel,
        };
        let mut exchange = Box::pin(async {
            let initialized=tokio::time::timeout(Duration::from_secs(30),connection.request(1,"initialize",json!({"protocolVersion":1,"clientCapabilities":{"fs":{"readTextFile":false,"writeTextFile":false},"terminal":false},"clientInfo":{"name":"wise","version":env!("CARGO_PKG_VERSION")}}))).await.map_err(|_|Error("ACP initialization timed out".into()))??;
            if initialized["protocolVersion"].as_u64() != Some(1) {
                return Err(Error("Agent did not negotiate ACP v1".into()));
            }
            let session = if let Some(session) = connection.run.session_id.clone() {
                if initialized["agentCapabilities"]["loadSession"].as_bool() != Some(true) {
                    return Err(Error(
                        "This ACP agent does not support session loading".into(),
                    ));
                }
                connection
                    .request(
                        2,
                        "session/load",
                        json!({"sessionId":session,"cwd":connection.run.workdir.as_ref().unwrap_or(&connection.run.worktree),"mcpServers":[]}),
                    )
                    .await?;
                session
            } else {
                let session = tokio::time::timeout(
                    Duration::from_secs(60),
                    connection.request(
                        2,
                        "session/new",
                        json!({"cwd":connection.run.workdir.as_ref().unwrap_or(&connection.run.worktree),"mcpServers":[]}),
                    ),
                )
                .await
                .map_err(|_| Error("ACP session creation timed out".into()))??;
                session["sessionId"]
                    .as_str()
                    .ok_or_else(|| Error("ACP session ID missing".into()))?
                    .to_owned()
            };
            connection.run.session_id = Some(session.clone());
            self.persist(connection.run).await?;
            let prompt = connection.run.prompt.clone();
            let result = connection
                .request(
                    3,
                    "session/prompt",
                    json!({"sessionId":session,"prompt":[{"type":"text","text":prompt}]}),
                )
                .await?;
            match result["stopReason"].as_str() {
                Some("end_turn") => Ok(RunState::Completed),
                Some("cancelled") => Ok(RunState::Cancelled),
                reason => Err(Error(format!(
                    "ACP turn stopped without completing: {reason:?}"
                ))),
            }
        });
        let mut heartbeat = tokio::time::interval(Duration::from_millis(100));
        let result = loop {
            tokio::select! {result=&mut exchange=>break result,_=heartbeat.tick()=>guard.observe()}
        };
        drop(exchange);
        let cancelled = *connection.cancel.borrow();
        if cancelled && let Some(session) = connection.run.session_id.clone() {
            let message = format!(
                "{}\n",
                json!({"jsonrpc":"2.0","method":"session/cancel","params":{"sessionId":session}})
            );
            let _ = tokio::time::timeout(
                Duration::from_millis(100),
                connection.input.write_all(message.as_bytes()),
            )
            .await;
        }
        guard.terminate();
        let _ = child.wait().await;
        drop(readers);
        // Clear pending requests even if the agent or persistence failed mid-request.
        let run_id = connection.run.id;
        let pending = self
            .db(move |s| s.list::<PermissionRequest>("permission"))
            .await?;
        for p in pending.into_iter().filter(|p| p.run_id == run_id) {
            self.0.approvals.lock().map_err(error)?.remove(&p.id);
            self.db(move |s| s.remove("permission", p.id)).await?;
        }
        if cancelled {
            Ok(RunState::Cancelled)
        } else {
            result
        }
    }
}
