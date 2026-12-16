//! The pending updates, as a command of the user's prints them: checked on
//! an interval and on request, and again once the update command exits.
//! Both commands run with `bash -c`.

use crate::snapshot::snapshots;
use futures::{
    FutureExt, Stream,
    future::{Fuse, FusedFuture},
};
use log::{debug, warn};
use serde::Deserialize;
use std::{
    future,
    pin::pin,
    process::Stdio,
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    process::Command,
    sync::{mpsc, watch},
    time::{Instant, sleep_until},
};

/// The shortest interval between two checks.
pub const MIN_INTERVAL: Duration = Duration::from_secs(60);

/// How the check command prints the updates.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash)]
#[cfg_attr(
    feature = "serde",
    derive(serde::Deserialize),
    serde(rename_all = "lowercase")
)]
pub enum Format {
    /// `package old -> new`, one per line. A line that does not read so is
    /// skipped.
    #[default]
    Lines,
    /// A JSON array of
    /// `{"package": "...", "from": "...", "to": "...", "source": "..."}`,
    /// only `package` required. An element that is not one is skipped, with
    /// a warning; an output that is not an array fails the check.
    Json,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Update {
    pub package: String,
    pub from: Option<String>,
    pub to: Option<String>,
    /// Where it comes from, e.g. the package manager or `flatpak`. Only in
    /// [`Format::Json`].
    pub source: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Status {
    #[default]
    Checking,
    Checked,
    /// The check command could not run, or it failed without printing any
    /// update: the last line it wrote to stderr, or why it could not run;
    /// `None` when it was killed by a signal without a word on stderr.
    Failed(Option<String>),
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UpdatesData {
    /// Of the check, which goes on while the update command runs.
    pub status: Status,
    /// Whether an update command runs.
    pub updating: bool,
    /// As the last check found them, kept while checking and updating; none
    /// after a check that failed.
    pub updates: Vec<Update>,
}

impl UpdatesData {
    /// Whether a command runs.
    pub fn is_busy(&self) -> bool {
        self.updating || self.status == Status::Checking
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct UpdatesConfig {
    pub check_cmd: String,
    pub update_cmd: String,
    /// At least [`MIN_INTERVAL`].
    pub interval: Duration,
    pub format: Format,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UpdatesCommand {
    /// Checks now, in place of a check that runs.
    Check,
    /// Runs the update command, then checks once it exits.
    Update,
}

/// The checks, on a task of their own that ends, killing a check that runs,
/// once every handle or every stream of [`Updates::updates`] is gone. An
/// update command that runs then is left to exit.
#[derive(Debug, Clone)]
pub struct Updates {
    commands: mpsc::UnboundedSender<UpdatesCommand>,
    data: watch::Sender<UpdatesData>,
    /// Keeps the task alive until the first stream takes it.
    first: Arc<Mutex<Option<watch::Receiver<UpdatesData>>>>,
}

impl Updates {
    /// Checks at once. It must be called within a Tokio runtime.
    pub fn start(config: UpdatesConfig) -> Self {
        let (commands, receiver) = mpsc::unbounded_channel();
        let (data, first) = watch::channel(UpdatesData::default());
        tokio::spawn(run(config, receiver, data.clone()));

        Self {
            commands,
            data,
            first: Arc::new(Mutex::new(Some(first))),
        }
    }

    /// The current state, then a snapshot per change. A consumer that falls
    /// behind gets the latest one.
    pub fn updates(&self) -> impl Stream<Item = UpdatesData> + Send + 'static {
        let first = self.first.lock().ok().and_then(|mut first| first.take());

        snapshots(first.unwrap_or_else(|| self.data.subscribe()))
    }

    pub fn execute(&self, command: UpdatesCommand) -> anyhow::Result<()> {
        self.commands.send(command)?;
        Ok(())
    }
}

async fn run(
    config: UpdatesConfig,
    mut commands: mpsc::UnboundedReceiver<UpdatesCommand>,
    data: watch::Sender<UpdatesData>,
) {
    let interval = config.interval.max(MIN_INTERVAL);
    let (updated, mut update_exits) = mpsc::unbounded_channel();
    let mut checking = pin!(Fuse::terminated());
    let mut next_check = Some(Instant::now());
    let mut updates_running = 0_usize;

    loop {
        tokio::select! {
            () = at(next_check), if checking.is_terminated() => {
                next_check = None;
                data.send_modify(|data| data.status = Status::Checking);
                checking.set(check(&config.check_cmd, config.format).fuse());
            }
            checked = &mut checking => {
                let wait = if checked.is_ok() { interval } else { MIN_INTERVAL };
                data.send_modify(|data| match checked {
                    Ok(updates) => {
                        data.status = Status::Checked;
                        data.updates = updates;
                    }
                    Err(error) => {
                        data.status = Status::Failed(error);
                        data.updates.clear();
                    }
                });
                next_check = next_check.or_else(|| Instant::now().checked_add(wait));
            }
            command = commands.recv() => match command {
                Some(UpdatesCommand::Check) => {
                    next_check = None;
                    data.send_modify(|data| data.status = Status::Checking);
                    checking.set(check(&config.check_cmd, config.format).fuse());
                }
                Some(UpdatesCommand::Update) => {
                    updates_running += 1;
                    data.send_modify(|data| data.updating = true);
                    let update_cmd = config.update_cmd.clone();
                    let updated = updated.clone();
                    tokio::spawn(async move {
                        update(&update_cmd).await;
                        let _ = updated.send(());
                    });
                }
                None => return,
            },
            Some(()) = update_exits.recv() => {
                updates_running -= 1;
                data.send_modify(|data| data.updating = updates_running > 0);
                next_check = Some(Instant::now());
            }
            () = data.closed() => return,
        }
    }
}

async fn at(time: Option<Instant>) {
    match time {
        Some(time) => sleep_until(time).await,
        None => future::pending().await,
    }
}

/// Waits for the command to exit and its output to close: a terminal it
/// starts in the background holds the output, so its end counts too.
async fn update(update_cmd: &str) {
    let output = Command::new("bash")
        .arg("-c")
        .arg(update_cmd)
        .stdin(Stdio::null())
        .output()
        .await;

    match output {
        Ok(output) if !output.status.success() => {
            warn!("The update command exited with {}", output.status);
        }
        Ok(_) => {}
        Err(err) => warn!("Failed to run the update command: {err}"),
    }
}

async fn check(check_cmd: &str, format: Format) -> Result<Vec<Update>, Option<String>> {
    let output = tokio::time::timeout(
        Duration::from_secs(60),
        Command::new("bash")
            .arg("-c")
            .arg(check_cmd)
            .stdin(Stdio::null())
            .kill_on_drop(true)
            .output(),
    )
    .await
    .map_err(|_| {
        warn!("The check for updates timed out after 60s");
        Some("update check timed out after 60s".to_string())
    })?
    .map_err(|err| {
        warn!("Failed to run the check for updates: {err}");
        Some(err.to_string())
    })?;

    judge(
        output.status.code(),
        &String::from_utf8_lossy(&output.stdout),
        &String::from_utf8_lossy(&output.stderr),
        format,
    )
}

/// What a check that exited with `code`, `None` for a signal, found.
///
/// An exit code other than 0 fails it only when no update decodes and stderr
/// says why: some check commands exit with a code other than 0 to say there
/// is nothing to update, and a command that runs two checks in a row exits as
/// the second does whatever the first printed. An output that does not decode
/// fails it, with stderr as the reason, or else the decoding error unless a
/// signal killed the check.
fn judge(
    code: Option<i32>,
    stdout: &str,
    stderr: &str,
    format: Format,
) -> Result<Vec<Update>, Option<String>> {
    let decoded = decode(stdout, format);
    if let Ok(updates) = &decoded
        && (code == Some(0) || !updates.is_empty())
    {
        debug!("{} updates found", updates.len());
        return decoded.map_err(Some);
    }

    let reason = stderr
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty())
        .map(str::to_string);

    match (code, reason, decoded) {
        (Some(_), None, Ok(updates)) => Ok(updates),
        (code, reason, decoded) => {
            let reason = reason.or_else(|| code.and(decoded.err()));
            warn!("The check for updates failed ({code:?}): {reason:?}");
            Err(reason)
        }
    }
}

fn decode(stdout: &str, format: Format) -> Result<Vec<Update>, String> {
    match format {
        Format::Lines => Ok(stdout.lines().filter_map(decode_line).collect()),
        Format::Json => decode_json(stdout),
    }
}

fn decode_line(line: &str) -> Option<Update> {
    let words: Vec<&str> = line.split_whitespace().collect();
    let [package, from, "->", to, ..] = words[..] else {
        return None;
    };

    Some(Update {
        package: package.to_string(),
        from: Some(from.to_string()),
        to: Some(to.to_string()),
        source: None,
    })
}

fn decode_json(stdout: &str) -> Result<Vec<Update>, String> {
    if stdout.trim().is_empty() {
        return Ok(Vec::new());
    }

    let values: Vec<serde_json::Value> =
        serde_json::from_str(stdout).map_err(|err| format!("Not a JSON array: {err}"))?;

    Ok(values.into_iter().filter_map(decode_update).collect())
}

fn decode_update(value: serde_json::Value) -> Option<Update> {
    let mut update = match Update::deserialize(&value) {
        Ok(update) if !update.package.trim().is_empty() => update,
        Ok(_) => {
            warn!("Update without a package skipped: {value}");
            return None;
        }
        Err(err) => {
            warn!("Update skipped, {err}: {value}");
            return None;
        }
    };
    for value in [&mut update.from, &mut update.to, &mut update.source] {
        value.take_if(|value| value.trim().is_empty());
    }

    Some(update)
}

#[cfg(test)]
mod tests {
    use super::*;
    use futures::StreamExt;

    fn update(package: &str, from: &str, to: &str, source: Option<&str>) -> Update {
        Update {
            package: package.to_string(),
            from: Some(from.to_string()),
            to: Some(to.to_string()),
            source: source.map(str::to_string),
        }
    }

    fn lines(stdout: &str) -> Vec<Update> {
        decode(stdout, Format::Lines).unwrap()
    }

    fn json(stdout: &str) -> Result<Vec<Update>, String> {
        decode(stdout, Format::Json)
    }

    #[test]
    fn lines_read_as_before() {
        assert_eq!(
            lines("firefox 120.0-1 -> 121.0-1\ncurl 8.5.0-1 -> 8.6.0-1\n"),
            [
                update("firefox", "120.0-1", "121.0-1", None),
                update("curl", "8.5.0-1", "8.6.0-1", None),
            ]
        );
    }

    #[test]
    fn lines_take_any_whitespace_and_trailing_words() {
        assert_eq!(
            lines("  lazygit\t0.52.0-1  ->   0.53.0-1  \n\nlinux 6.1-1 -> 6.2-1 [ignored]"),
            [
                update("lazygit", "0.52.0-1", "0.53.0-1", None),
                update("linux", "6.1-1", "6.2-1", None),
            ]
        );
    }

    #[test]
    fn lines_skip_what_is_too_short() {
        assert_eq!(lines("Reading package lists...\nerror\nfoo 1 ->"), []);
    }

    #[test]
    fn lines_need_the_arrow() {
        assert_eq!(
            lines("Checking for updates...\nfirefox 1 => 2\nlinux 6.1-1 -> 6.2-1"),
            [update("linux", "6.1-1", "6.2-1", None)]
        );
    }

    #[test]
    fn json_takes_an_array() {
        let stdout = r#"[
  {"package": "firefox", "from": "120.0-1", "to": "121.0-1", "source": "apt"},
  {"package": "curl", "from": "8.5.0-1", "to": "8.6.0-1", "source": "apt", "extra": 1}
]"#;

        assert_eq!(
            json(stdout),
            Ok(vec![
                update("firefox", "120.0-1", "121.0-1", Some("apt")),
                update("curl", "8.5.0-1", "8.6.0-1", Some("apt")),
            ])
        );
    }

    #[test]
    fn json_needs_only_the_package() {
        assert_eq!(
            json(r#"[{"package": "org.gimp.GIMP", "source": "flatpak", "from": ""}]"#),
            Ok(vec![Update {
                package: "org.gimp.GIMP".to_string(),
                from: None,
                to: None,
                source: Some("flatpak".to_string()),
            }])
        );
    }

    #[test]
    fn json_skips_what_is_not_an_update() {
        let packages = json(r#"[{"from": "1"}, {"package": ""}, [1], "x", {"package": "ok"}]"#)
            .unwrap()
            .into_iter()
            .map(|update| update.package)
            .collect::<Vec<_>>();

        assert_eq!(packages, ["ok"]);
    }

    #[test]
    fn json_with_nothing_printed_is_up_to_date() {
        assert_eq!(json(" \n"), Ok(vec![]));
        assert_eq!(json("[]"), Ok(vec![]));
    }

    #[test]
    fn json_that_is_not_an_array_fails() {
        for stdout in [
            "firefox 120.0-1 -> 121.0-1",
            r#"{"package": "firefox"}"#,
            "{\"package\": \"firefox\"}\n{\"package\": \"curl\"}",
            r#"[{"package": "firefox"}"#,
        ] {
            assert!(json(stdout).is_err(), "{stdout}");
        }
    }

    #[test]
    fn json_that_does_not_decode_fails_the_check() {
        assert_eq!(
            judge(Some(0), "[{", "", Format::Json),
            Err(Some(
                "Not a JSON array: EOF while parsing an object at line 1 column 2".to_string()
            ))
        );
        assert_eq!(
            judge(Some(1), "", "no network", Format::Json),
            Err(Some("no network".to_string()))
        );
        assert_eq!(
            judge(Some(1), "[{", "no network", Format::Json),
            Err(Some("no network".to_string()))
        );
        assert_eq!(judge(None, "[{", "", Format::Json), Err(None));
    }

    async fn checked(script: &str) -> Result<Vec<Update>, Option<String>> {
        check(script, Format::Lines).await
    }

    #[tokio::test]
    async fn exit_code_without_stderr_is_up_to_date() {
        assert_eq!(checked("exit 2").await, Ok(vec![]));
        assert_eq!(checked("true; exit 1").await, Ok(vec![]));
    }

    #[tokio::test]
    async fn updates_printed_count_whatever_the_exit_code() {
        assert_eq!(
            checked("printf 'firefox 1 -> 2\\n'; echo 'mirror down' >&2; exit 1").await,
            Ok(vec![update("firefox", "1", "2", None)])
        );
    }

    #[tokio::test]
    async fn a_failure_said_on_stderr_fails_the_check() {
        assert_eq!(
            checked("echo starting >&2; echo '==> ERROR: no network' >&2; echo >&2; exit 1").await,
            Err(Some("==> ERROR: no network".to_string()))
        );
        assert!(
            checked("this-command-does-not-exist-ashell")
                .await
                .unwrap_err()
                .is_some_and(|reason| !reason.is_empty())
        );
    }

    #[tokio::test]
    async fn stderr_does_not_fail_a_check_that_exits_0() {
        assert_eq!(checked("echo warning >&2").await, Ok(vec![]));
    }

    #[tokio::test]
    async fn a_signal_fails_the_check() {
        assert_eq!(checked("kill -TERM $$").await, Err(None));
        assert_eq!(
            checked("echo 'out of memory' >&2; kill -TERM $$").await,
            Err(Some("out of memory".to_string()))
        );
    }

    fn start(check_cmd: &str, update_cmd: &str, interval: Duration) -> Updates {
        Updates::start(UpdatesConfig {
            check_cmd: check_cmd.to_string(),
            update_cmd: update_cmd.to_string(),
            interval,
            format: Format::Lines,
        })
    }

    const HOUR: Duration = Duration::from_secs(3600);

    /// The next snapshot `wanted` takes, within five seconds.
    async fn until(
        stream: &mut (impl Stream<Item = UpdatesData> + Unpin),
        wanted: impl Fn(&UpdatesData) -> bool,
    ) -> UpdatesData {
        tokio::time::timeout(Duration::from_secs(5), async {
            loop {
                let data = stream.next().await.unwrap();
                if wanted(&data) {
                    return data;
                }
            }
        })
        .await
        .unwrap()
    }

    fn settled(data: &UpdatesData) -> bool {
        !data.is_busy()
    }

    fn checking(data: &UpdatesData) -> bool {
        data.status == Status::Checking
    }

    #[tokio::test]
    async fn it_checks_and_updates_on_request() {
        let updates = start("printf 'firefox 1 -> 2\\n'", "sleep 0.2", HOUR);
        let mut stream = Box::pin(updates.updates());

        let data = until(&mut stream, settled).await;
        assert_eq!(data.status, Status::Checked);
        assert_eq!(data.updates.len(), 1);

        updates.execute(UpdatesCommand::Update).unwrap();
        until(&mut stream, |data| data.updating).await;
        let data = until(&mut stream, settled).await;
        assert_eq!(data.status, Status::Checked);
    }

    #[tokio::test]
    async fn checks_go_on_while_an_update_runs() {
        let updates = start("sleep 0.2", "sleep 2", HOUR);
        let mut stream = Box::pin(updates.updates());
        until(&mut stream, settled).await;

        updates.execute(UpdatesCommand::Update).unwrap();
        until(&mut stream, |data| data.updating).await;
        updates.execute(UpdatesCommand::Check).unwrap();
        until(&mut stream, checking).await;
        let data = until(&mut stream, |data| data.status == Status::Checked).await;
        assert!(data.updating);
    }

    /// A file of its own for a test, gone once it is dropped.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(test: &str) -> Self {
            let path =
                std::env::temp_dir().join(format!("ashell-updates-{test}-{}", std::process::id()));
            let _ = std::fs::remove_file(&path);
            Self(path)
        }

        fn path(&self) -> String {
            self.0.display().to_string()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.0);
        }
    }

    #[tokio::test]
    async fn every_update_runs() {
        let runs = Scratch::new("runs");
        let updates = start(
            "true",
            &format!("echo run >> '{}'; sleep 0.3", runs.path()),
            HOUR,
        );
        let mut stream = Box::pin(updates.updates());
        until(&mut stream, settled).await;

        updates.execute(UpdatesCommand::Update).unwrap();
        until(&mut stream, |data| data.updating).await;
        updates.execute(UpdatesCommand::Update).unwrap();
        until(&mut stream, |data| !data.updating).await;

        assert_eq!(std::fs::read_to_string(&runs.0).unwrap().lines().count(), 2);
    }

    #[tokio::test]
    async fn check_now_replaces_a_hung_check() {
        let hung = Scratch::new("hung");
        let updates = start(
            &format!(
                "[ -e '{0}' ] || {{ touch '{0}'; exec sleep 30; }}",
                hung.path()
            ),
            "true",
            HOUR,
        );
        let mut stream = Box::pin(updates.updates());
        until(&mut stream, checking).await;
        while !hung.0.exists() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }

        updates.execute(UpdatesCommand::Check).unwrap();
        assert_eq!(until(&mut stream, settled).await.status, Status::Checked);
    }

    #[tokio::test]
    async fn an_update_asked_during_the_check_after_an_update_runs() {
        let updates = start("sleep 0.3", "sleep 0.2", HOUR);
        let mut stream = Box::pin(updates.updates());
        until(&mut stream, settled).await;

        updates.execute(UpdatesCommand::Update).unwrap();
        until(&mut stream, |data| data.updating).await;
        until(&mut stream, |data| !data.updating).await;
        updates.execute(UpdatesCommand::Update).unwrap();
        until(&mut stream, |data| data.updating).await;
    }

    #[tokio::test]
    async fn any_interval_works() {
        let updates = start("sleep 0.1", "true", Duration::from_secs(u64::MAX));
        let mut stream = Box::pin(updates.updates());
        until(&mut stream, settled).await;

        updates.execute(UpdatesCommand::Check).unwrap();
        until(&mut stream, checking).await;
        until(&mut stream, settled).await;
    }

    #[tokio::test]
    async fn the_first_stream_may_come_after_the_first_check() {
        let updates = start("sleep 0.1", "true", HOUR);
        tokio::time::sleep(Duration::from_millis(500)).await;
        let mut stream = Box::pin(updates.updates());
        until(&mut stream, settled).await;

        updates.execute(UpdatesCommand::Check).unwrap();
        until(&mut stream, checking).await;
        until(&mut stream, settled).await;
    }

    #[tokio::test]
    async fn it_ends_once_no_stream_is_left_killing_its_check() {
        let updates = start("sleep 30", "true", HOUR);
        let mut stream = Box::pin(updates.updates());
        until(&mut stream, checking).await;
        drop(stream);

        tokio::time::timeout(Duration::from_secs(5), async {
            while !updates.commands.is_closed() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
    }
}
