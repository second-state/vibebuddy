//! A private Codex login for voice commands. Never share the user's credential file.
use super::*;
use std::sync::atomic::Ordering;

const LOGIN_TIMEOUT: Duration = Duration::from_secs(10 * 60);
const MIGRATED: &str = ".independent-auth-v1";
const AUTH_CHANGE: &str = ".auth-change-pending";

#[derive(Clone, Default, Serialize)]
pub struct Status {
    pub state: State,
}

#[derive(Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    #[default]
    SignedOut,
    Pending,
    SignedIn,
    Failed,
    Expired,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Login,
    Cancel,
    Logout,
}

#[derive(Default)]
pub(super) struct Flow {
    pub status: Status,
    pending: Option<Pending>,
    generation: u64,
    probe: std::sync::Weak<()>,
    reset_pending: Option<State>,
    pub(super) recovery_required: bool,
}

impl Flow {
    pub(super) fn recover(home: &Path) -> Self {
        // An interrupted operation may already have changed credentials. Never resume its old thread blindly.
        let recovery_required = !matches!(std::fs::symlink_metadata(home.join(AUTH_CHANGE)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound);
        Self {
            status: Status { state: if recovery_required { State::Failed } else { State::SignedOut } },
            recovery_required,
            ..Self::default()
        }
    }
}

struct Pending {
    client: Client,
    incoming: mpsc::UnboundedReceiver<Incoming>,
    child: Option<tokio::process::Child>,
    id: String,
    url: String,
    deadline: tokio::time::Instant,
}

impl Pending {
    async fn stop(mut self) {
        if let Some(child) = self.child.as_mut() {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
    }
}

impl Resident {
    /// This is an explicit UI action, never part of a readiness check.
    pub async fn codex_auth(&self, action: Action) -> Result<Option<String>, ResidentError> {
        // Cancelling a browser flow does not use the voice session or change credentials.
        if matches!(action, Action::Cancel) {
            return self.cancel_codex_login().await;
        }
        let mut session =
            self.session.try_lock().map_err(|_| ResidentError::Rpc("The buddy is answering. Try again when it finishes.".into()))?;
        let mut flow = self.auth.lock().await;
        self.retry_auth_reset(&mut flow)?;
        if matches!(action, Action::Login)
            && let Some(pending) = &flow.pending
        {
            return Ok(Some(pending.url.clone()));
        }
        flow.generation = flow.generation.wrapping_add(1);
        if let Some(pending) = flow.pending.take() {
            // Its callback may have committed credentials already. A replacement operation must not release
            // this guard on any early error, even before the replacement app-server is started.
            flow.recovery_required = true;
            flow.status.state = State::Failed;
            self.auth_pending.store(true, Ordering::Release);
            self.note(Some(Problem::CodexLoggedOut));
            cancel_pending(pending).await;
        }
        self.auth_pending.store(flow.recovery_required, Ordering::Release);
        if let Some(mut running) = session.take()
            && let Some(child) = running._child.as_mut()
        {
            let _ = child.start_kill();
            let _ = child.wait().await;
        }
        prepare_codex_home(&self.codex_home, &self.user_codex_home)
            .map_err(|_| ResidentError::Rpc("VibeBuddy cannot prepare its Codex login storage.".into()))?;
        // Persist the guard BEFORE Codex can change credentials, including a crash before its completion event.
        std::fs::File::create(self.codex_home.join(AUTH_CHANGE))
            .and_then(|file| file.sync_all())
            .map_err(|_| ResidentError::Rpc("VibeBuddy cannot record its Codex authentication change.".into()))?;
        // Keep the saved thread until Codex confirms the authentication change succeeded.
        let result = tokio::time::timeout(REQUEST_TIMEOUT, self.open_auth(action))
            .await
            .unwrap_or_else(|_| Err(ResidentError::Rpc("Codex sign-in did not respond. Try again.".into())));
        match result {
            Ok(Some(pending)) => {
                let url = pending.url.clone();
                flow.pending = Some(pending);
                flow.status.state = State::Pending;
                self.auth_pending.store(true, Ordering::Release);
                self.note(Some(Problem::CodexLoggedOut));
                Ok(Some(url))
            }
            Ok(None) => {
                // account/logout has acknowledged success.
                flow.reset_pending = Some(State::SignedOut);
                self.retry_auth_reset(&mut flow)?;
                Ok(None)
            }
            Err(error) => {
                // A lost RPC response cannot prove that credentials stayed unchanged.
                let _ = self.finish_failed_auth(&mut flow, State::Failed, false);
                Err(error)
            }
        }
    }

    async fn cancel_codex_login(&self) -> Result<Option<String>, ResidentError> {
        let mut flow = self.auth.lock().await;
        // A completion may already be queued while the UI still shows Cancel.
        self.poll_auth_locked(&mut flow).await;
        let Some(pending) = flow.pending.as_ref() else {
            return Ok(None);
        };
        let cancelled = matches!(
            tokio::time::timeout(Duration::from_secs(5), request(&pending.client, "account/login/cancel", json!({"loginId": pending.id}))).await,
            Ok(Ok(answer)) if answer.get("status").and_then(Value::as_str) == Some("canceled")
        );
        // A successful callback can race the cancellation acknowledgement too.
        self.poll_auth_locked(&mut flow).await;
        if let Some(pending) = flow.pending.take() {
            pending.stop().await;
            flow.generation = flow.generation.wrapping_add(1);
            self.finish_failed_auth(&mut flow, State::SignedOut, cancelled)?;
        }
        Ok(None)
    }

    fn remove_auth_guard(&self) -> std::io::Result<()> {
        match std::fs::remove_file(self.codex_home.join(AUTH_CHANGE)) {
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            result => result,
        }
    }

    fn finish_failed_auth(&self, flow: &mut Flow, state: State, confirmed_unchanged: bool) -> Result<(), ResidentError> {
        if !confirmed_unchanged {
            flow.recovery_required = true;
        }
        if !flow.recovery_required && self.remove_auth_guard().is_err() {
            flow.recovery_required = true;
            flow.status.state = State::Failed;
            self.auth_pending.store(true, Ordering::Release);
            self.note(Some(Problem::CodexAuthUnavailable));
            return Err(ResidentError::Rpc("VibeBuddy cannot clear its Codex authentication change.".into()));
        }
        flow.status.state = state;
        self.auth_pending.store(flow.recovery_required, Ordering::Release);
        self.note(Some(Problem::CodexLoggedOut));
        Ok(())
    }

    /// Only successful login/logout may discard a saved thread. If saving fails, keep voice blocked and retry
    /// from polling instead of resuming the previous account's thread with newly acquired credentials.
    fn retry_auth_reset(&self, flow: &mut Flow) -> Result<(), ResidentError> {
        let Some(state) = flow.reset_pending else {
            return Ok(());
        };
        self.auth_pending.store(true, Ordering::Release);
        if save(&self.state_file, &Saved::default())
            .and_then(|_| std::fs::OpenOptions::new().write(true).open(&self.state_file)?.sync_all())
            .and_then(|_| self.remove_auth_guard())
            .is_err()
        {
            flow.status.state = State::Failed;
            self.note(Some(Problem::CodexAuthUnavailable));
            return Err(ResidentError::Rpc("VibeBuddy cannot reset its Codex session.".into()));
        }
        *self.thread_id.lock().expect("thread id lock") = None;
        *self.spoke_as.lock().expect("spoke as lock") = None;
        self.bump_revision();
        flow.reset_pending = None;
        flow.recovery_required = false;
        flow.status.state = state;
        self.auth_pending.store(false, Ordering::Release);
        self.note(if state == State::SignedIn { None } else { Some(Problem::CodexLoggedOut) });
        self.codex_readiness.lock().expect("readiness lock").checked = None;
        Ok(())
    }

    /// Run a potentially slow CLI probe without the auth mutex. Only its generation may publish its answer.
    /// The weak token also prevents overlapping probes, and expires if the caller is cancelled.
    pub(super) async fn refresh_codex_login(&self, probe: impl std::future::Future<Output = Option<Problem>>) {
        let token = Arc::new(());
        let generation = {
            let mut flow = self.auth.lock().await;
            if self.auth_pending.load(Ordering::Acquire) || flow.probe.upgrade().is_some() {
                return;
            }
            flow.probe = Arc::downgrade(&token);
            flow.generation
        };
        let problem = probe.await;
        let mut flow = self.auth.lock().await;
        if flow.generation != generation || self.auth_pending.load(Ordering::Acquire) {
            return;
        }
        match problem {
            None => flow.status.state = State::SignedIn,
            Some(Problem::CodexLoggedOut) if flow.status.state == State::SignedIn => flow.status.state = State::SignedOut,
            _ => {}
        }
        self.note(problem);
    }

    async fn open_auth(&self, action: Action) -> Result<Option<Pending>, ResidentError> {
        let (pipes, _) = match &self.launcher {
            Launcher::Codex => tokio::time::timeout(REQUEST_TIMEOUT, spawn_codex(&self.codex_home))
                .await
                .map_err(|_| ResidentError::Rpc("Codex did not start. Update the Codex CLI and try again.".into()))??,
            #[cfg(test)]
            Launcher::Fake(connect) => (connect(), None),
        };
        let (client, incoming) = Client::spawn(pipes.reader, pipes.writer);
        // Keep the child owned throughout the handshake, including every error path.
        let mut pending = Pending {
            client,
            incoming,
            child: pipes.child,
            id: String::new(),
            url: String::new(),
            deadline: tokio::time::Instant::now() + LOGIN_TIMEOUT,
        };
        let result = async {
            request(&pending.client, "initialize", json!({"clientInfo": {"name": "vibebuddy", "version": env!("CARGO_PKG_VERSION")}}))
                .await?;
            pending.client.notify("initialized").await?;
            if matches!(action, Action::Logout) {
                request(&pending.client, "account/logout", json!({})).await?;
                return Ok(false);
            }
            let answer = request(&pending.client, "account/login/start", json!({"type": "chatgpt"})).await?;
            pending.id = answer
                .get("loginId")
                .and_then(Value::as_str)
                .filter(|id| !id.is_empty())
                .ok_or_else(|| ResidentError::Rpc("Codex returned no login ID. Update the Codex CLI and try again.".into()))?
                .to_owned();
            pending.url = answer
                .get("authUrl")
                .and_then(Value::as_str)
                .filter(|url| login_url(url))
                .ok_or_else(|| ResidentError::Rpc("Codex returned an unsupported login URL.".into()))?
                .to_owned();
            Ok::<_, ResidentError>(true)
        }
        .await;
        match result {
            Ok(true) => Ok(Some(pending)),
            other => {
                pending.stop().await;
                other.map(|_| None)
            }
        }
    }

    /// Called even with voice off. No browser or login process is started by polling.
    pub async fn poll_codex_auth(&self) -> Status {
        let mut flow = self.auth.lock().await;
        self.poll_auth_locked(&mut flow).await;
        flow.status.clone()
    }

    async fn poll_auth_locked(&self, flow: &mut Flow) {
        if flow.reset_pending.is_some() {
            let _ = self.retry_auth_reset(flow);
            return;
        }
        let mut finished = None;
        let mut confirmed_unchanged = false;
        if let Some(pending) = flow.pending.as_mut() {
            while let Ok(message) = pending.incoming.try_recv() {
                match message {
                    Incoming::Notification { method, params }
                        if method == "account/login/completed" && params.get("loginId").and_then(Value::as_str) == Some(&pending.id) =>
                    {
                        confirmed_unchanged = params.get("success").and_then(Value::as_bool) == Some(false);
                        finished = Some(if params.get("success").and_then(Value::as_bool) == Some(true) {
                            State::SignedIn
                        } else {
                            State::Failed
                        });
                        break;
                    }
                    Incoming::Request { id, .. } => {
                        let _ = pending.client.respond_error(id, -32601, "No tools are available during login").await;
                    }
                    _ => {}
                }
            }
            if finished.is_none() && (pending.client.is_closed() || tokio::time::Instant::now() >= pending.deadline) {
                finished = Some(if pending.client.is_closed() { State::Failed } else { State::Expired });
            }
        }
        if let Some(state) = finished {
            if let Some(pending) = flow.pending.take() {
                pending.stop().await;
            }
            flow.generation = flow.generation.wrapping_add(1);
            if state == State::SignedIn {
                flow.reset_pending = Some(state);
                let _ = self.retry_auth_reset(flow);
            } else {
                let _ = self.finish_failed_auth(flow, state, confirmed_unchanged);
                self.codex_readiness.lock().expect("readiness lock").checked = None;
            }
        }
    }
}

async fn cancel_pending(pending: Pending) {
    let _ = tokio::time::timeout(Duration::from_secs(5), request(&pending.client, "account/login/cancel", json!({"loginId": pending.id})))
        .await;
    pending.stop().await;
}

fn login_url(url: &str) -> bool {
    ["https://auth.openai.com/", "https://auth0.openai.com/", "https://chatgpt.com/"].iter().any(|prefix| url.starts_with(prefix))
        && !url.chars().any(char::is_control)
}

/// Upgrade old shared credentials once. A plain legacy file may be a former hard link whose other name was
/// atomically replaced; it must not be reused as an independent refresh token. New private logins survive checks.
pub(super) fn prepare(home: &Path, user: &Path) -> std::io::Result<()> {
    static PREPARING: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let _guard = PREPARING.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    std::fs::create_dir_all(home)?;
    if std::fs::canonicalize(user).is_ok_and(|user| std::fs::canonicalize(home).is_ok_and(|home| home == user)) {
        return Err(std::io::Error::other("the voice Codex home must differ from the user's Codex home"));
    }
    #[cfg(unix)]
    std::fs::set_permissions(home, std::os::unix::fs::PermissionsExt::from_mode(0o700))?;
    let auth = home.join("auth.json");
    let marker = home.join(MIGRATED);
    let metadata = match std::fs::symlink_metadata(&auth) {
        Ok(metadata) => Some(metadata),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => None,
        Err(error) => return Err(error),
    };
    if let Some(metadata) = metadata
        && (!marker.is_file() || metadata.file_type().is_symlink() || multiple_links(&auth, &metadata)?)
    {
        // Unlink just this directory entry. Renaming it to a backup would leave the hard-link count unchanged.
        std::fs::remove_file(&auth)?;
    }
    if !marker.is_file() {
        std::fs::write(marker, b"1\n")?;
    }
    Ok(())
}

#[cfg(unix)]
fn multiple_links(_: &Path, metadata: &std::fs::Metadata) -> std::io::Result<bool> {
    use std::os::unix::fs::MetadataExt;
    Ok(metadata.nlink() > 1)
}

#[cfg(windows)]
fn multiple_links(path: &Path, _: &std::fs::Metadata) -> std::io::Result<bool> {
    use std::os::windows::io::AsRawHandle;
    use windows_sys::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};
    let file = std::fs::File::open(path)?;
    // SAFETY: file remains open and info is a valid output structure.
    unsafe {
        let mut info: BY_HANDLE_FILE_INFORMATION = std::mem::zeroed();
        if GetFileInformationByHandle(file.as_raw_handle(), &mut info) == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(info.nNumberOfLinks > 1)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    fn directory(label: &str) -> PathBuf {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
        let dir = std::env::temp_dir().join(format!(
            "vibebuddy-private-auth-{label}-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn upgrade_unlinks_shared_credentials_and_preserves_private_atomic_replacements() {
        let dir = directory("hardlink");
        let (home, user) = (dir.join("voice"), dir.join("user"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&user).unwrap();
        let source = user.join("auth.json");
        let target = home.join("auth.json");
        std::fs::write(&source, b"user credentials").unwrap();
        std::fs::hard_link(&source, &target).unwrap();
        prepare(&home, &user).unwrap();
        assert!(!target.exists());
        assert!(!multiple_links(&source, &std::fs::metadata(&source).unwrap()).unwrap());
        assert_eq!(std::fs::read(&source).unwrap(), b"user credentials");
        std::fs::write(&target, b"private login").unwrap();
        prepare(&home, &user).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"private login");
        // Simulate a credential writer replacing the file, rather than truncating it.
        std::fs::write(home.join("replacement"), b"refreshed login").unwrap();
        std::fs::remove_file(&target).unwrap();
        std::fs::rename(home.join("replacement"), &target).unwrap();
        prepare(&home, &user).unwrap();
        assert_eq!(std::fs::read(&target).unwrap(), b"refreshed login");
        assert_eq!(std::fs::read(&source).unwrap(), b"user credentials");
        // A downgrade may have reintroduced a hard link after the migration marker was written.
        std::fs::remove_file(&target).unwrap();
        std::fs::hard_link(&source, &target).unwrap();
        prepare(&home, &user).unwrap();
        assert!(!target.exists());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn upgrade_discards_stale_legacy_tokens_and_rejects_the_users_home() {
        let dir = directory("stale");
        let home = dir.join("voice");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join("auth.json"), b"old shared token").unwrap();
        prepare(&home, &dir.join("missing-user-home")).unwrap();
        assert!(!home.join("auth.json").exists());
        std::fs::write(home.join("auth.json"), b"keep me").unwrap();
        assert!(prepare(&home, &home).is_err());
        assert_eq!(std::fs::read(home.join("auth.json")).unwrap(), b"keep me");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn upgrade_unlinks_symlinks_without_following_the_target() {
        use std::os::unix::fs::{PermissionsExt, symlink};
        let dir = directory("symlink");
        let home = dir.join("voice");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(dir.join("auth.json"), b"user").unwrap();
        symlink(dir.join("auth.json"), home.join("auth.json")).unwrap();
        prepare(&home, &dir).unwrap();
        assert_eq!(std::fs::read(dir.join("auth.json")).unwrap(), b"user");
        assert!(!home.join("auth.json").exists());
        assert_eq!(std::fs::metadata(&home).unwrap().permissions().mode() & 0o777, 0o700);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn migration_runs_with_voice_off_and_never_starts_codex() {
        let dir = directory("off");
        let home = dir.join(CODEX_HOME_DIR);
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(dir.join("source"), b"user").unwrap();
        std::fs::hard_link(dir.join("source"), home.join("auth.json")).unwrap();
        let resident = Resident::new(false, &dir, Launcher::Fake(Box::new(|| panic!("voice is off"))), Arc::default());
        resident.check_readiness().await;
        assert!(!home.join("auth.json").exists());
        assert_eq!(std::fs::read(dir.join("source")).unwrap(), b"user");
        std::fs::write(home.join("auth.json"), b"private login").unwrap();
        drop(resident);
        let restarted = Resident::new(false, &dir, Launcher::Fake(Box::new(|| panic!("voice is off"))), Arc::default());
        restarted.check_readiness().await;
        assert_eq!(std::fs::read(home.join("auth.json")).unwrap(), b"private login");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[derive(Clone, Copy)]
    enum Fault {
        Reject(&'static str),
        Stall(&'static str),
    }

    fn fake(dir: &Path, outcome: Option<bool>) -> Resident {
        fake_with_fault(dir, outcome, None)
    }

    fn fake_with_fault(dir: &Path, outcome: Option<bool>, fault: Option<Fault>) -> Resident {
        let guard = dir.join(CODEX_HOME_DIR).join(AUTH_CHANGE);
        let launch = move || {
            assert!(guard.is_file(), "the recovery guard must exist before Codex starts");
            let (client, server) = tokio::io::duplex(8192);
            let (reader, writer) = tokio::io::split(client);
            let (read, mut write) = tokio::io::split(server);
            tokio::spawn(async move {
                let mut lines = BufReader::new(read).lines();
                while let Ok(Some(line)) = lines.next_line().await {
                    let request: Value = serde_json::from_str(&line).unwrap();
                    let Some(id) = request.get("id") else {
                        continue;
                    };
                    let method = request["method"].as_str().unwrap();
                    if matches!(fault, Some(Fault::Stall(target)) if target == method) {
                        continue;
                    }
                    if matches!(fault, Some(Fault::Reject(target)) if target == method) {
                        let error = json!({"id": id, "error": {"code": -1, "message": "test rejection"}});
                        let _ = write.write_all(format!("{error}\n").as_bytes()).await;
                        continue;
                    }
                    let result = match method {
                        "initialize" | "account/logout" => json!({}),
                        "account/login/cancel" => json!({"status": if outcome == Some(true) { "notFound" } else { "canceled" }}),
                        "account/login/start" => {
                            json!({"loginId": "login-1", "authUrl": "https://auth.openai.com/authorize?state=test"})
                        }
                        _ => panic!("unexpected request {method}"),
                    };
                    if write.write_all(format!("{}\n", json!({"id": id, "result": result})).as_bytes()).await.is_err() {
                        break;
                    }
                    if method == "account/login/start"
                        && let Some(success) = outcome
                    {
                        let message = json!({"method":"account/login/completed", "params":{"loginId":"login-1", "success":success}});
                        let _ = write.write_all(format!("{message}\n").as_bytes()).await;
                    }
                }
            });
            Pipes { reader: Box::new(reader), writer: Box::new(writer), child: None }
        };
        Resident::new(false, dir, Launcher::Fake(Box::new(launch)), Arc::default())
    }

    #[tokio::test]
    async fn browser_login_completion_failure_cancel_and_logout_are_observed() {
        for success in [true, false] {
            let dir = directory("login");
            let resident = fake(&dir, Some(success));
            assert!(resident.codex_auth(Action::Login).await.unwrap().unwrap().starts_with("https://auth.openai.com/"));
            // The notification is delivered independently of the login/start response.
            for _ in 0..20 {
                tokio::task::yield_now().await;
                if resident.poll_codex_auth().await.state != State::Pending {
                    break;
                }
            }
            assert!(resident.poll_codex_auth().await.state == if success { State::SignedIn } else { State::Failed });
            resident.codex_auth(Action::Logout).await.unwrap();
            assert!(resident.poll_codex_auth().await.state == State::SignedOut);
            std::fs::remove_dir_all(dir).unwrap();
        }
        let dir = directory("cancel");
        let resident = fake(&dir, None);
        let url = resident.codex_auth(Action::Login).await.unwrap();
        assert_eq!(resident.codex_auth(Action::Login).await.unwrap(), url, "a double click reuses the pending login");
        resident.codex_auth(Action::Cancel).await.unwrap();
        assert!(resident.poll_codex_auth().await.state == State::SignedOut);
        assert!(!resident.auth_pending.load(Ordering::Acquire));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test(start_paused = true)]
    async fn an_abandoned_browser_login_expires_even_when_voice_is_off() {
        let dir = directory("expiry");
        let resident = fake(&dir, None);
        resident.codex_auth(Action::Login).await.unwrap();
        tokio::time::advance(LOGIN_TIMEOUT + Duration::from_secs(1)).await;
        resident.check_readiness().await;
        assert!(resident.poll_codex_auth().await.state == State::Expired);
        assert!(resident.auth_pending.load(Ordering::Acquire), "an unconfirmed timeout keeps the recovery guard");
        std::fs::remove_dir_all(dir).unwrap();
    }

    fn seed_thread(resident: &Resident) -> Vec<u8> {
        let saved = Saved {
            thread_id: Some("original-thread".into()),
            codex_version: Some("original-version".into()),
            persona: Some("original-persona".into()),
        };
        save(&resident.state_file, &saved).unwrap();
        *resident.thread_id.lock().unwrap() = saved.thread_id;
        *resident.spoke_as.lock().unwrap() = saved.persona;
        std::fs::read(&resident.state_file).unwrap()
    }

    fn assert_thread_kept(resident: &Resident, before: &[u8]) {
        assert_eq!(std::fs::read(&resident.state_file).unwrap(), before);
        assert_eq!(resident.thread_id.lock().unwrap().as_deref(), Some("original-thread"));
        assert_eq!(resident.spoke_as.lock().unwrap().as_deref(), Some("original-persona"));
    }

    fn assert_thread_reset(resident: &Resident) {
        assert!(!resident.codex_home.join(AUTH_CHANGE).exists());
        let saved = load(&resident.state_file);
        assert!(saved.thread_id.is_none() && saved.persona.is_none() && saved.codex_version.is_none());
        assert!(resident.thread_id.lock().unwrap().is_none());
        assert!(resident.spoke_as.lock().unwrap().is_none());
    }

    async fn settled(resident: &Resident) -> State {
        for _ in 0..20 {
            tokio::task::yield_now().await;
            let state = resident.poll_codex_auth().await.state;
            if state != State::Pending {
                return state;
            }
        }
        panic!("login did not settle");
    }

    #[tokio::test]
    async fn only_successful_login_or_logout_resets_the_saved_thread() {
        for success in [false, true] {
            let dir = directory("thread-completion");
            let resident = fake(&dir, Some(success));
            let before = seed_thread(&resident);
            resident.codex_auth(Action::Login).await.unwrap();
            assert_thread_kept(&resident, &before);
            assert!(settled(&resident).await == if success { State::SignedIn } else { State::Failed });
            if success {
                assert_thread_reset(&resident);
            } else {
                assert_thread_kept(&resident, &before);
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
        for rejected in [false, true] {
            let dir = directory("thread-logout");
            let resident = fake_with_fault(&dir, None, rejected.then_some(Fault::Reject("account/logout")));
            let before = seed_thread(&resident);
            assert_eq!(resident.codex_auth(Action::Logout).await.is_err(), rejected);
            if rejected {
                assert_thread_kept(&resident, &before);
            } else {
                assert_thread_reset(&resident);
            }
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[tokio::test(start_paused = true)]
    async fn rejected_or_timed_out_login_does_not_discard_thread_metadata() {
        for fault in [Fault::Reject("initialize"), Fault::Reject("account/login/start"), Fault::Stall("account/login/start")] {
            let dir = directory("thread-start-error");
            let resident = fake_with_fault(&dir, None, Some(fault));
            let before = seed_thread(&resident);
            assert!(resident.codex_auth(Action::Login).await.is_err());
            assert_thread_kept(&resident, &before);
            std::fs::remove_dir_all(dir).unwrap();
        }
        let dir = directory("thread-expiry");
        let resident = fake(&dir, None);
        let before = seed_thread(&resident);
        resident.codex_auth(Action::Login).await.unwrap();
        tokio::time::advance(LOGIN_TIMEOUT + Duration::from_secs(1)).await;
        assert!(resident.poll_codex_auth().await.state == State::Expired);
        assert_thread_kept(&resident, &before);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn cancel_preserves_the_thread_and_does_not_need_the_voice_session_lock() {
        let dir = directory("cancel-thread");
        let resident = fake(&dir, None);
        let before = seed_thread(&resident);
        resident.codex_auth(Action::Login).await.unwrap();
        let _session = resident.session.lock().await;
        resident.codex_auth(Action::Cancel).await.unwrap();
        assert_thread_kept(&resident, &before);
        assert!(!resident.auth_pending.load(Ordering::Acquire));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn cancel_after_completion_is_a_noop_including_a_queued_completion() {
        for poll_first in [false, true] {
            let dir = directory("cancel-completed");
            let resident = fake(&dir, Some(true));
            resident.codex_auth(Action::Login).await.unwrap();
            for _ in 0..20 {
                tokio::task::yield_now().await;
            }
            if poll_first {
                assert!(settled(&resident).await == State::SignedIn);
            }
            let _session = resident.session.lock().await;
            resident.codex_auth(Action::Cancel).await.unwrap();
            assert!(resident.poll_codex_auth().await.state == State::SignedIn);
            assert!(resident.codex_readiness.lock().unwrap().problem.is_none());
            let before = seed_thread(&resident);
            let revision = resident.revision();
            let checked = resident.codex_readiness.lock().unwrap().checked;
            resident.codex_auth(Action::Cancel).await.unwrap();
            assert_thread_kept(&resident, &before);
            assert_eq!(resident.revision(), revision);
            assert_eq!(resident.codex_readiness.lock().unwrap().checked, checked);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[tokio::test]
    async fn a_slow_probe_does_not_block_auth_or_overwrite_a_newer_login_or_logout() {
        for login in [true, false] {
            let dir = directory("slow-probe");
            let resident = Arc::new(fake(&dir, Some(true)));
            let (started, waiting) = tokio::sync::oneshot::channel();
            let (release, released) = tokio::sync::oneshot::channel();
            let checking = resident.clone();
            let task = tokio::spawn(async move {
                checking
                    .refresh_codex_login(async {
                        let _ = started.send(());
                        released.await.unwrap();
                        if login { Some(Problem::CodexLoggedOut) } else { None }
                    })
                    .await;
            });
            waiting.await.unwrap();
            tokio::time::timeout(Duration::from_millis(100), resident.poll_codex_auth()).await.unwrap();
            resident.refresh_codex_login(async { panic!("overlapping probe") }).await;
            tokio::time::timeout(Duration::from_secs(1), resident.codex_auth(if login { Action::Login } else { Action::Logout }))
                .await
                .unwrap()
                .unwrap();
            let expected = if login { State::SignedIn } else { State::SignedOut };
            assert!(settled(&resident).await == expected);
            let checked = resident.codex_readiness.lock().unwrap().checked;
            release.send(()).unwrap();
            task.await.unwrap();
            assert!(resident.poll_codex_auth().await.state == expected);
            assert_eq!(resident.codex_readiness.lock().unwrap().checked, checked);
            std::fs::remove_dir_all(dir).unwrap();
        }
    }

    #[tokio::test]
    async fn a_failed_thread_reset_blocks_voice_until_the_save_can_be_retried() {
        let dir = directory("reset-storage");
        let resident = fake(&dir, Some(true));
        let before = seed_thread(&resident);
        let backup = resident.state_file.with_extension("backup");
        std::fs::rename(&resident.state_file, &backup).unwrap();
        std::fs::create_dir(&resident.state_file).unwrap();
        resident.codex_auth(Action::Login).await.unwrap();
        assert!(settled(&resident).await == State::Failed);
        assert!(resident.auth_pending.load(Ordering::Acquire));
        assert_eq!(std::fs::read(&backup).unwrap(), before);
        assert_eq!(resident.thread_id.lock().unwrap().as_deref(), Some("original-thread"));
        assert_eq!(resident.codex_readiness.lock().unwrap().problem, Some(Problem::CodexAuthUnavailable));
        std::fs::remove_dir(&resident.state_file).unwrap();
        std::fs::rename(&backup, &resident.state_file).unwrap();
        assert!(resident.poll_codex_auth().await.state == State::SignedIn);
        assert!(!resident.auth_pending.load(Ordering::Acquire));
        assert_thread_reset(&resident);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn a_failed_thread_reset_stays_blocked_after_restart() {
        let dir = directory("reset-restart");
        let resident = fake(&dir, Some(true));
        let before = seed_thread(&resident);
        let backup = resident.state_file.with_extension("backup");
        std::fs::rename(&resident.state_file, &backup).unwrap();
        std::fs::create_dir(&resident.state_file).unwrap();
        resident.codex_auth(Action::Login).await.unwrap();
        assert!(settled(&resident).await == State::Failed);
        // Restore writable storage with the OLD metadata, then simulate a daemon restart before its retry.
        std::fs::remove_dir(&resident.state_file).unwrap();
        std::fs::rename(&backup, &resident.state_file).unwrap();
        drop(resident);
        let restarted = fake_with_fault(&dir, None, Some(Fault::Reject("account/login/start")));
        assert_thread_kept(&restarted, &before);
        assert!(restarted.auth_pending.load(Ordering::Acquire));
        restarted.codex_auth(Action::Cancel).await.unwrap();
        restarted.refresh_codex_login(async { panic!("an old thread must not be made ready") }).await;
        assert!(matches!(restarted.start(&Persona::of(&crate::persona::Wearing::default())).await, Err(ResidentError::NotLoggedIn)));
        assert!(restarted.codex_auth(Action::Login).await.is_err());
        assert_thread_kept(&restarted, &before);
        assert!(restarted.auth_pending.load(Ordering::Acquire));
        drop(restarted);
        let recovered = fake(&dir, Some(true));
        assert!(recovered.auth_pending.load(Ordering::Acquire));
        recovered.codex_auth(Action::Login).await.unwrap();
        assert!(settled(&recovered).await == State::SignedIn);
        assert_thread_reset(&recovered);
        drop(recovered);
        let clean = fake(&dir, None);
        assert!(!clean.auth_pending.load(Ordering::Acquire));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn an_interrupted_login_keeps_metadata_but_requires_auth_recovery_after_restart() {
        let dir = directory("pending-restart");
        let resident = fake(&dir, None);
        let before = seed_thread(&resident);
        resident.codex_auth(Action::Login).await.unwrap();
        drop(resident);
        let restarted = fake(&dir, None);
        assert_thread_kept(&restarted, &before);
        assert!(restarted.auth_pending.load(Ordering::Acquire));
        restarted.codex_auth(Action::Cancel).await.unwrap();
        assert!(restarted.auth_pending.load(Ordering::Acquire));
        restarted.codex_auth(Action::Logout).await.unwrap();
        assert_thread_reset(&restarted);
        assert!(!restarted.auth_pending.load(Ordering::Acquire));
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn replacing_a_completed_but_unpolled_login_keeps_the_guard_on_early_failure() {
        let dir = directory("replace-pending");
        let resident = fake(&dir, Some(true));
        let before = seed_thread(&resident);
        resident.codex_auth(Action::Login).await.unwrap();
        for _ in 0..20 {
            tokio::task::yield_now().await;
        }
        let guard = resident.codex_home.join(AUTH_CHANGE);
        std::fs::remove_file(&guard).unwrap();
        std::fs::create_dir(&guard).unwrap();
        assert!(resident.codex_auth(Action::Logout).await.is_err());
        assert!(resident.auth_pending.load(Ordering::Acquire));
        assert!(resident.poll_codex_auth().await.state == State::Failed);
        assert_thread_kept(&resident, &before);
        assert!(matches!(resident.start(&Persona::of(&crate::persona::Wearing::default())).await, Err(ResidentError::NotLoggedIn)));
        drop(resident);
        // An explicitly failed retry cannot clear the uncertainty from the first callback.
        let failed = fake(&dir, Some(false));
        std::fs::remove_dir(&guard).unwrap();
        failed.codex_auth(Action::Login).await.unwrap();
        assert!(settled(&failed).await == State::Failed);
        assert!(failed.auth_pending.load(Ordering::Acquire));
        assert_thread_kept(&failed, &before);
        drop(failed);
        let recovered = fake(&dir, Some(true));
        recovered.codex_auth(Action::Login).await.unwrap();
        assert!(settled(&recovered).await == State::SignedIn);
        assert_thread_reset(&recovered);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn an_unwritable_recovery_guard_prevents_starting_authentication() {
        let dir = directory("guard-write");
        let resident = Resident::new(false, &dir, Launcher::Fake(Box::new(|| panic!("must not launch Codex"))), Arc::default());
        let before = seed_thread(&resident);
        std::fs::create_dir(resident.codex_home.join(AUTH_CHANGE)).unwrap();
        assert!(resident.codex_auth(Action::Login).await.is_err());
        assert_thread_kept(&resident, &before);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[tokio::test]
    async fn cancelling_a_probe_allows_the_next_readiness_check() {
        let dir = directory("aborted-probe");
        let resident = Arc::new(fake(&dir, None));
        let (started, waiting) = tokio::sync::oneshot::channel();
        let checking = resident.clone();
        let task = tokio::spawn(async move {
            checking
                .refresh_codex_login(async {
                    let _ = started.send(());
                    std::future::pending().await
                })
                .await;
        });
        waiting.await.unwrap();
        task.abort();
        assert!(task.await.unwrap_err().is_cancelled());
        resident.refresh_codex_login(async { None }).await;
        assert!(resident.poll_codex_auth().await.state == State::SignedIn);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn login_urls_are_only_openai_https_pages() {
        assert!(login_url("https://auth.openai.com/authorize?state=test"));
        for url in [
            "file:///etc/passwd",
            "https://auth.openai.com.evil.test/",
            "https://auth.openai.com@evil.test/",
            "http://auth.openai.com/",
            "https://auth.openai.com/\n",
        ] {
            assert!(!login_url(url));
        }
    }

    #[cfg(windows)]
    #[tokio::test]
    async fn timing_out_a_cli_probe_terminates_the_process() {
        use windows_sys::Win32::Foundation::{CloseHandle, WAIT_OBJECT_0};
        use windows_sys::Win32::System::Threading::{OpenProcess, WaitForSingleObject};
        let dir = directory("probe");
        let program = PathBuf::from(std::env::var_os("WINDIR").unwrap()).join("System32/WindowsPowerShell/v1.0/powershell.exe");
        let child = codex_command(&program, &dir)
            .args(["-NoProfile", "-NonInteractive", "-Command", "Start-Sleep -Seconds 30"])
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .spawn()
            .unwrap();
        // Hold a synchronize-only handle across cancellation, so PID reuse cannot fool the assertion.
        let handle = unsafe { OpenProcess(0x0010_0000, 0, child.id().unwrap()) };
        assert!(!handle.is_null());
        assert!(tokio::time::timeout(Duration::from_millis(100), child.wait_with_output()).await.is_err());
        let result = unsafe { WaitForSingleObject(handle, 5_000) };
        unsafe {
            CloseHandle(handle);
        }
        assert_eq!(result, WAIT_OBJECT_0, "the timed-out probe is still alive");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
