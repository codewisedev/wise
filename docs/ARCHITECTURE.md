# Architecture

Wise is a single local application, not a server/client port. Its source is independently implemented in Rust. The reference product's code, assets, namespaced packages, and database schema are not copied.

- **wise-domain**: serializable records, typed commands, run states, provider capabilities, missed-occurrence policy.
- **wise-storage**: bundled SQLite, schema versioning, transactional run start/completion, paginated transcript events, backup integrity checks.
- **wise-runtime**: local application service, serialized SQLite workers, scheduler, process supervision, provider adapters, Git worktrees and review.
- **wise-desktop**: Iced views, editor state, asynchronous commands, event subscriptions, native tray integration.

The desktop sends commands to Engine. Engine runs database work on blocking workers, serializes writes through one connection, and spawns supervised runs on a dedicated Tokio runtime. Structured events are persisted incrementally, before the next snapshot reaches the UI. No HTTP listener is opened.

A run is Queued, Running, then Completed, Failed, Cancelled, or Interrupted. Start and finalization update the run and its issue in one transaction. Terminal persistence failures remain visible and retry; clean shutdown is refused while final state remains unsaved. Run/provider identity is recorded so a session cannot accidentally be resumed through a different provider.

Every fresh run gets a detached worktree at the repository's current HEAD. Existing uncommitted changes in the original checkout are not copied. Resume reuses its previous worktree and provider session. Worktrees are never merged, reset, or deleted automatically. Review includes committed differences since the run's base, tracked working changes, and untracked text files; binary/large/symlink files are identified for inspection.

The UI reads up to 200 events per page and caps displayed text at 250 KB. Full transcripts remain in SQLite and can be exported. Historical pages do not follow new output; Latest returns to live mode. Asynchronous events and diffs are correlated with run identity and request generation to reject stale results.

Schedules use UTC timestamps and minute intervals. One scheduler serializes schedule edits and dispatch decisions. More than 30 seconds late means missed; there is no automatic catch-up. Capacity conflicts produce an inbox notice, not an invisible retry loop.

Credentials stay with providers. Known inherited credential values and credential-shaped JSON fields are redacted before transcript persistence; arbitrary freeform output may still contain sensitive project content. SQLite backups are unencrypted and should be stored accordingly.

The desktop pet is the same program started a second time as `wise --pet <file>`. It never opens the data directory. The main window writes one JSON line to its standard input whenever the state it should show changes; the pet writes one word (`open`, `runs`, `inbox`, `hide`) to its standard output when it is clicked, and leaves when its input closes. On Linux it is started without `WAYLAND_DISPLAY`, so it is an X11 (XWayland) window: a native Wayland window can neither choose its position nor stay above others. It draws in software, so it needs no GPU context of its own. That X11 window keeps one size, with room for the speech bubble on every side, and the X server passes the pointer through all of it but the robot and the bubble (`pet/x11.rs`): a window that grows under the pointer is black until its next frame, and loses the pointer. On other systems the window grows with the bubble. Its art is drawn in code (`pet/sprite.rs`). After three failed starts Wise stops trying and says why in Settings.
