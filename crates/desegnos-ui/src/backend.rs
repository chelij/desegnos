//! Client for the existing native operations, over a private inherited pipe.
use serde_json::{Value, json};
use std::{
    collections::HashMap,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
};

type Reply = Result<Value, Value>;
type Pending = Arc<Mutex<HashMap<u64, Sender<Reply>>>>;
pub struct Backend {
    input: Option<ChildStdin>,
    child: Option<Child>,
    next: AtomicU64,
    pending: Pending,
    executable: PathBuf,
    pub events: Receiver<(String, Value)>,
}
impl Backend {
    pub fn start() -> anyhow::Result<Self> {
        let executable = std::env::var_os("DESEGNOS_NATIVE_BINARY")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::env::current_exe()
                    .unwrap()
                    .with_file_name(if cfg!(windows) {
                        "desegnos.exe"
                    } else {
                        "desegnos"
                    })
            });
        let mut child = Command::new(&executable)
            .arg("--gpui-backend")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| {
                anyhow::anyhow!(
                    "Couldn't start Desegnos's native services ({}): {e}",
                    executable.display()
                )
            })?;
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        let pending: Pending = Arc::default();
        let responses = pending.clone();
        let (events, receive_events) = mpsc::channel();
        std::thread::Builder::new().name("desegnos-native-responses".into()).spawn(move||{
            for line in BufReader::new(output).lines(){let Ok(line)=line else{break;};let Ok(value)=serde_json::from_str::<Value>(&line)else{continue;};
                if let Some(event)=value["event"].as_str(){let _=events.send((event.into(),value["value"].clone()));continue;}
                let Some(id)=value["id"].as_u64()else{continue;};
                if let Some(waiter)=responses.lock().unwrap().remove(&id){let _=waiter.send(if let Some(error)=value.get("error"){Err(error.clone())}else{Ok(value["value"].clone())});}
            }
            let error=json!({"kind":"command","message":"Desegnos's native services stopped. Your latest published edits are kept for recovery."});
            for (_,waiter) in responses.lock().unwrap().drain(){let _=waiter.send(Err(error.clone()));}
        })?;
        Ok(Self {
            input: Some(input),
            child: Some(child),
            next: AtomicU64::new(1),
            pending,
            executable,
            events: receive_events,
        })
    }
    pub fn restart(&mut self) -> anyhow::Result<()> {
        let executable = if cfg!(target_os = "linux") {
            std::env::var_os("APPIMAGE")
                .map(PathBuf::from)
                .unwrap_or_else(|| self.executable.clone())
        } else {
            self.executable.clone()
        };
        self.restart_with(executable)
    }
    fn restart_with(&mut self, executable: PathBuf) -> anyhow::Result<()> {
        if let Some(mut input) = self.input.take() {
            input.write_all(b"{\"id\":0,\"command\":\"__quit\"}\n")?;
            input.flush()?;
        }
        if let Some(child) = &mut self.child {
            let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
            loop {
                if child.try_wait()?.is_some() {
                    break;
                }
                anyhow::ensure!(
                    std::time::Instant::now() < deadline,
                    "The update is installed. Close Desegnos and open it again to finish restarting."
                );
                std::thread::sleep(std::time::Duration::from_millis(10));
            }
        }
        self.child = None;
        Command::new(executable)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
            .map_err(|_| {
                anyhow::anyhow!(
                    "The update is installed. Open Desegnos again to finish restarting."
                )
            })?;
        Ok(())
    }
    pub fn request(&mut self, command: &str, args: Value) -> Receiver<Reply> {
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let (send, receive) = mpsc::channel();
        self.pending.lock().unwrap().insert(id, send);
        let result = (|| -> std::io::Result<()> {
            let input = self
                .input
                .as_mut()
                .ok_or_else(|| std::io::Error::other("Native services are closed"))?;
            serde_json::to_writer(&mut *input, &json!({"id":id,"command":command,"args":args}))?;
            input.write_all(b"\n")?;
            input.flush()
        })();
        if let Err(error) = result
            && let Some(waiter) = self.pending.lock().unwrap().remove(&id)
        {
            let _ = waiter.send(Err(json!({"kind":"command","message":error.to_string()})));
        }
        receive
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::{Backend, Command, Pending, Stdio};
    use std::{
        fs,
        os::unix::fs::PermissionsExt,
        sync::{atomic::AtomicU64, mpsc},
        time::{Duration, Instant},
    };

    #[test]
    fn restarting_flushes_and_stops_the_host_before_launching_the_normal_entry() {
        let directory =
            std::env::temp_dir().join(format!("desegnos-restart-{}", uuid::Uuid::new_v4()));
        fs::create_dir(&directory).unwrap();
        let executable = directory.join("editor-entry");
        let host_log = directory.join("host-command");
        fs::write(
            &executable,
            "#!/bin/sh\nprintf '%s' \"$#\" > \"${0}.started\"\n",
        )
        .unwrap();
        fs::set_permissions(&executable, fs::Permissions::from_mode(0o700)).unwrap();
        let mut child = Command::new("sh")
            .args([
                "-c",
                "IFS= read -r command; printf '%s' \"$command\" > \"$1\"",
                "host",
            ])
            .arg(&host_log)
            .stdin(Stdio::piped())
            .spawn()
            .unwrap();
        let input = child.stdin.take();
        let (_, events) = mpsc::channel();
        let mut backend = Backend {
            input,
            child: Some(child),
            next: AtomicU64::new(1),
            pending: Pending::default(),
            executable: executable.clone(),
            events,
        };
        backend.restart_with(executable.clone()).unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&host_log).unwrap())
                .unwrap()["command"],
            "__quit"
        );
        let started = executable.with_file_name("editor-entry.started");
        let deadline = Instant::now() + Duration::from_secs(2);
        while !started.exists() && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert_eq!(
            fs::read_to_string(started).unwrap(),
            "0",
            "the restarted entry must not inherit --gpui-backend"
        );
        assert!(backend.child.is_none());
        assert!(backend.input.is_none());
        drop(backend);
        fs::remove_dir_all(directory).unwrap();
    }
}
impl Drop for Backend {
    fn drop(&mut self) {
        if std::thread::panicking() {
            let reply=self.request("record_frontend_crash",json!({"message":"The GPUI editor panicked.","stack":std::backtrace::Backtrace::force_capture().to_string()}));
            let _ = reply.recv_timeout(std::time::Duration::from_secs(1));
        }
        if let Some(mut input) = self.input.take() {
            let _ = input.write_all(b"{\"id\":0,\"command\":\"__quit\"}\n");
            let _ = input.flush();
            drop(input);
        }
        if let Some(mut child) = self.child.take() {
            let _ = std::thread::Builder::new()
                .name("desegnos-native-shutdown".into())
                .spawn(move || {
                    let _ = child.wait();
                });
        }
    }
}
