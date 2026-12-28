use desegnos_core::Project;
use serde::{
    Deserialize, Deserializer, Serialize,
    de::{self, DeserializeSeed, MapAccess, Visitor, value::StrDeserializer},
};
use serde_json::{Value, json, value::RawValue};
use std::{
    borrow::Cow,
    collections::{BTreeMap, HashMap},
    io::{BufRead, BufReader, BufWriter, Read, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
        mpsc::{self, Receiver, Sender},
    },
    task::{Context, Poll, Waker},
};

#[derive(Default)]
struct WakeState {
    awake: bool,
    waker: Option<Waker>,
}

#[derive(Default)]
pub struct WakeSignal {
    state: Mutex<WakeState>,
}

impl WakeSignal {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn signal(&self) {
        let waker = {
            let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
            state.awake = true;
            state.waker.take()
        };
        if let Some(waker) = waker {
            waker.wake();
        }
    }

    pub fn poll(&self, cx: &mut Context<'_>) -> Poll<()> {
        let mut state = self.state.lock().unwrap_or_else(|e| e.into_inner());
        if state.awake {
            state.awake = false;
            return Poll::Ready(());
        }
        state.waker = Some(cx.waker().clone());
        Poll::Pending
    }

    pub async fn wait(&self, timer: impl std::future::Future) {
        let mut timer = std::pin::pin!(timer);
        std::future::poll_fn(|cx| {
            if self.poll(cx).is_ready() {
                return Poll::Ready(());
            }
            if std::future::Future::poll(timer.as_mut(), cx).is_ready() {
                return Poll::Ready(());
            }
            Poll::Pending
        })
        .await;
        self.state.lock().unwrap_or_else(|e| e.into_inner()).waker = None;
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PictureCache {
    project_id: uuid::Uuid,
    picture_ids: Vec<uuid::Uuid>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Request<'a> {
    id: u64,
    command: &'a str,
    args: Value,
    #[serde(skip_serializing_if = "Option::is_none")]
    picture_cache: Option<PictureCache>,
}

fn write_request(input: impl Write, request: &Request<'_>) -> std::io::Result<()> {
    let mut input = BufWriter::with_capacity(128 * 1024, input);
    let result = (|| {
        serde_json::to_writer(&mut input, request)?;
        input.write_all(b"\n")?;
        input.flush()
    })();
    let _ = input.into_parts();
    result
}

#[derive(Debug)]
pub enum ReplyValue {
    Value(Value),
    Workspace(Box<WorkspaceReply>),
    Saved(Box<WorkspaceReply>),
}

impl ReplyValue {
    pub fn metadata(&self) -> Option<&Value> {
        match self {
            Self::Value(value) => Some(value),
            Self::Workspace(workspace) | Self::Saved(workspace) => Some(&workspace.metadata),
        }
    }
}

#[derive(Debug)]
pub struct WorkspaceReply {
    pub project: Project,
    pub picture_ids: Option<Vec<uuid::Uuid>>,
    pub metadata: Value,
}

pub type Reply = Result<ReplyValue, Value>;
type Pending = Arc<Mutex<HashMap<u64, Sender<Reply>>>>;

const LARGE_REPLY_BYTES: usize = 128 * 1024;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawSuccess<'a> {
    id: u64,
    #[serde(borrow)]
    value: &'a RawValue,
}

enum ParsedLine {
    Event(String, Value),
    Reply(u64, Reply),
}

fn raw_value(raw: &RawValue) -> Option<Value> {
    serde_json::from_str(raw.get()).ok()
}

struct ProjectWireDeserializer<'a, D> {
    inner: &'a mut D,
    omitted: &'a mut Option<bool>,
    picture_ids: &'a mut Option<Vec<uuid::Uuid>>,
}

impl<'de, 'a, D> Deserializer<'de> for ProjectWireDeserializer<'a, D>
where
    &'a mut D: Deserializer<'de>,
{
    type Error = <&'a mut D as Deserializer<'de>>::Error;

    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.inner.deserialize_map(WireProjectMapVisitor {
            visitor,
            omitted: self.omitted,
            picture_ids: self.picture_ids,
        })
    }

    fn deserialize_map<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        self.deserialize_any(visitor)
    }

    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        _fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        self.deserialize_any(visitor)
    }

    serde::forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple
        tuple_struct enum identifier ignored_any
    }
}

struct WireProjectMapVisitor<'a, V> {
    visitor: V,
    omitted: &'a mut Option<bool>,
    picture_ids: &'a mut Option<Vec<uuid::Uuid>>,
}

impl<'de, V: Visitor<'de>> Visitor<'de> for WireProjectMapVisitor<'_, V> {
    type Value = V::Value;

    fn expecting(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.visitor.expecting(formatter)
    }

    fn visit_map<A: MapAccess<'de>>(self, map: A) -> Result<Self::Value, A::Error> {
        self.visitor.visit_map(FilteredProjectMapAccess {
            map,
            omitted: self.omitted,
            picture_ids: self.picture_ids,
        })
    }
}

struct FilteredProjectMapAccess<'a, A> {
    map: A,
    omitted: &'a mut Option<bool>,
    picture_ids: &'a mut Option<Vec<uuid::Uuid>>,
}

impl<'de, A: MapAccess<'de>> MapAccess<'de> for FilteredProjectMapAccess<'_, A> {
    type Error = A::Error;

    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        while let Some(key) = self.map.next_key::<Cow<'de, str>>()? {
            match key.as_ref() {
                "picturesOmitted" => {
                    if self.omitted.is_some() {
                        return Err(de::Error::duplicate_field("picturesOmitted"));
                    }
                    *self.omitted = Some(self.map.next_value()?);
                }
                "pictureIds" => {
                    if self.picture_ids.is_some() {
                        return Err(de::Error::duplicate_field("pictureIds"));
                    }
                    *self.picture_ids = Some(self.map.next_value()?);
                }
                field => {
                    let value = seed.deserialize(StrDeserializer::<A::Error>::new(field))?;
                    return Ok(Some(value));
                }
            }
        }
        Ok(None)
    }

    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, Self::Error> {
        self.map.next_value_seed(seed)
    }
}

fn typed_project(raw: &RawValue) -> Option<(Project, Option<Vec<uuid::Uuid>>)> {
    let mut inner = serde_json::Deserializer::from_str(raw.get());
    let mut omitted = None;
    let mut picture_ids = None;
    let project = Project::deserialize(ProjectWireDeserializer {
        inner: &mut inner,
        omitted: &mut omitted,
        picture_ids: &mut picture_ids,
    })
    .ok()?;
    inner.end().ok()?;
    match (omitted, picture_ids) {
        (None, None) => Some((project, None)),
        (Some(true), Some(picture_ids)) => Some((project, Some(picture_ids))),
        _ => None,
    }
}

fn typed_workspace(raw: &RawValue) -> Option<WorkspaceReply> {
    let mut fields = serde_json::from_str::<BTreeMap<String, &RawValue>>(raw.get()).ok()?;
    let project = fields.remove("project")?;
    fields.get("openProjects")?;
    if fields.contains_key("status") || fields.contains_key("workspace") || fields.contains_key("geometryDelta") || project.get() == "null" {
        return None;
    }
    let (project, picture_ids) = typed_project(project)?;
    let mut metadata = fields
        .into_iter()
        .map(|(key, raw)| Some((key, raw_value(raw)?)))
        .collect::<Option<serde_json::Map<String, Value>>>()?;
    metadata.insert("project".into(), Value::Null);
    Some(WorkspaceReply {
        project,
        picture_ids,
        metadata: Value::Object(metadata),
    })
}

fn typed_saved_workspace(raw: &RawValue) -> Option<WorkspaceReply> {
    let mut fields = serde_json::from_str::<BTreeMap<String, &RawValue>>(raw.get()).ok()?;
    let status = fields.remove("status")?;
    let workspace = fields.remove("workspace")?;
    if !fields.is_empty() || serde_json::from_str::<&str>(status.get()).ok()? != "saved" {
        return None;
    }
    typed_workspace(workspace)
}

fn parse_workspace_line(line: &str) -> Option<ParsedLine> {
    let envelope = serde_json::from_str::<RawSuccess>(line).ok()?;
    if let Some(reply) = typed_workspace(envelope.value) {
        return Some(ParsedLine::Reply(
            envelope.id,
            Ok(ReplyValue::Workspace(Box::new(reply))),
        ));
    }
    let reply = typed_saved_workspace(envelope.value)?;
    Some(ParsedLine::Reply(
        envelope.id,
        Ok(ReplyValue::Saved(Box::new(reply))),
    ))
}

fn parse_legacy_line(line: &str) -> Option<ParsedLine> {
    let Value::Object(mut envelope) = serde_json::from_str(line).ok()? else {
        return None;
    };
    if let Some(Value::String(event)) = envelope.remove("event") {
        return Some(ParsedLine::Event(
            event,
            envelope.remove("value").unwrap_or(Value::Null),
        ));
    }
    let id = envelope.get("id").and_then(Value::as_u64)?;
    let reply = match envelope.remove("error") {
        Some(error) => Err(error),
        None => Ok(ReplyValue::Value(
            envelope.remove("value").unwrap_or(Value::Null),
        )),
    };
    Some(ParsedLine::Reply(id, reply))
}

fn parse_line(line: &str) -> Option<ParsedLine> {
    if line.len() >= LARGE_REPLY_BYTES || line.contains("\"openProjects\"") {
        parse_workspace_line(line).or_else(|| parse_legacy_line(line))
    } else {
        parse_legacy_line(line)
    }
}

fn spawn_response_reader(
    output: impl Read + Send + 'static,
    responses: Pending,
    events: Sender<(String, Value)>,
    wake: Arc<WakeSignal>,
) -> std::io::Result<()> {
    std::thread::Builder::new()
        .name("desegnos-native-responses".into())
        .spawn(move || {
            for line in BufReader::new(output).lines() {
                let Ok(line) = line else { break };
                let Some(parsed) = parse_line(&line) else {
                    continue;
                };
                match parsed {
                    ParsedLine::Event(event, value) => {
                        let _ = events.send((event, value));
                        wake.signal();
                    }
                    ParsedLine::Reply(id, reply) => {
                        if let Some(waiter) = responses.lock().unwrap().remove(&id) {
                            let _ = waiter.send(reply);
                            wake.signal();
                        }
                    }
                }
            }
            let error = json!({"kind":"command","message":
                "Desegnos's native services stopped. Your latest published edits are kept for recovery."});
            let mut woke = false;
            for (_, waiter) in responses.lock().unwrap().drain() {
                let _ = waiter.send(Err(error.clone()));
                woke = true;
            }
            if woke {
                wake.signal();
            }
        })
        .map(|_| ())
}

pub struct Backend {
    host: Option<desegnos_desktop::host::AppHandle>,
    #[cfg(test)]
    mock: Option<Arc<dyn Fn(&str, &Value) -> Reply + Send + Sync>>,
    input: Option<ChildStdin>,
    child: Option<Child>,
    next: AtomicU64,
    pending: Pending,
    wake: Arc<WakeSignal>,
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
        let pending: Pending = Arc::default();
        let wake = Arc::new(WakeSignal::new());
        let (events, receive_events) = mpsc::channel();
        let out_of_process = std::env::var_os("DESEGNOS_OUT_OF_PROCESS_BACKEND")
            .is_some_and(|v| !v.is_empty() && v != "0");
        if !out_of_process {
            let wake_cb = wake.clone();
            let host = desegnos_desktop::initialize_host(Some((
                events,
                Arc::new(move || wake_cb.signal()),
            )))
            .map_err(anyhow::Error::msg)?;
            return Ok(Self {
                host: Some(host),
                #[cfg(test)]
                mock: None,
                input: None,
                child: None,
                next: AtomicU64::new(1),
                pending,
                wake,
                executable,
                events: receive_events,
            });
        }
        let backend_executable = std::env::var_os("DESEGNOS_NATIVE_BINARY")
            .map(PathBuf::from)
            .unwrap_or_else(|| std::env::current_exe().unwrap());
        let mut command = Command::new(&backend_executable);
        #[cfg(target_os = "linux")]
        if let Some((key, value)) = crate::backend_environment::explicit_sync_override() {
            command.env(key, value);
        }
        let mut child = command
            .arg("--gpui-backend")
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::inherit())
            .spawn()
            .map_err(|e| {
                anyhow::anyhow!(
                    "Couldn't start Desegnos's native services ({}): {e}",
                    backend_executable.display()
                )
            })?;
        let input = child.stdin.take().unwrap();
        let output = child.stdout.take().unwrap();
        spawn_response_reader(output, pending.clone(), events, wake.clone())?;
        Ok(Self {
            host: None,
            #[cfg(test)]
            mock: None,
            input: Some(input),
            child: Some(child),
            next: AtomicU64::new(1),
            pending,
            wake,
            executable,
            events: receive_events,
        })
    }

    #[cfg(test)]
    pub fn mock(handler: impl Fn(&str, &Value) -> Reply + Send + Sync + 'static) -> Self {
        let (_events_tx, events) = mpsc::channel();
        Self {
            host: None,
            mock: Some(Arc::new(handler)),
            input: None,
            child: None,
            next: AtomicU64::new(1),
            pending: Pending::default(),
            wake: Arc::new(WakeSignal::new()),
            executable: PathBuf::new(),
            events,
        }
    }

    #[cfg(test)]
    pub fn is_mock(&self) -> bool {
        self.mock.is_some()
    }

    pub fn wake_signal(&self) -> Arc<WakeSignal> {
        self.wake.clone()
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
        if let Some(app) = self.host.take() {
            desegnos_desktop::shutdown_host(&app);
        }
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
                    "Close Desegnos and open it again to finish restarting."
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
            .map_err(|_| anyhow::anyhow!("Open Desegnos again to finish restarting."))?;
        Ok(())
    }
    pub fn request(&mut self, command: &str, args: Value) -> Receiver<Reply> {
        self.request_inner(command, args, None)
    }

    pub fn request_with_picture_cache(
        &mut self,
        command: &str,
        args: Value,
        project_id: uuid::Uuid,
        picture_ids: impl IntoIterator<Item = uuid::Uuid>,
    ) -> Receiver<Reply> {
        let picture_cache = PictureCache {
            project_id,
            picture_ids: picture_ids.into_iter().collect(),
        };
        self.request_inner(command, args, Some(picture_cache))
    }

    fn request_inner(
        &mut self,
        command: &str,
        args: Value,
        picture_cache: Option<PictureCache>,
    ) -> Receiver<Reply> {
        let (send, receive) = mpsc::channel();
        #[cfg(test)]
        if let Some(handler) = &self.mock {
            let _ = send.send(handler(command, &args));
            self.wake.signal();
            return receive;
        }
        if let Some(app) = &self.host {
            let wake = self.wake.clone();
            desegnos_desktop::dispatch_in_process(
                app.clone(),
                command.to_owned(),
                args,
                move |result| {
                    let reply = result.map(|in_process| match in_process {
                        desegnos_desktop::InProcessReply::Value(value) => ReplyValue::Value(value),
                        desegnos_desktop::InProcessReply::Workspace { metadata, project } => {
                            ReplyValue::Workspace(Box::new(WorkspaceReply {
                                project,
                                picture_ids: None,
                                metadata,
                            }))
                        }
                        desegnos_desktop::InProcessReply::Saved { metadata, project } => {
                            ReplyValue::Saved(Box::new(WorkspaceReply {
                                project,
                                picture_ids: None,
                                metadata,
                            }))
                        }
                    });
                    let _ = send.send(reply);
                    wake.signal();
                },
            );
            return receive;
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        self.pending.lock().unwrap().insert(id, send);
        let result = (|| -> std::io::Result<()> {
            let input = self
                .input
                .as_mut()
                .ok_or_else(|| std::io::Error::other("Native services are closed"))?;
            write_request(
                input,
                &Request {
                    id,
                    command,
                    args,
                    picture_cache,
                },
            )
        })();
        if let Err(error) = result
            && let Some(waiter) = self.pending.lock().unwrap().remove(&id)
        {
            let _ = waiter.send(Err(json!({"kind":"command","message":error.to_string()})));
            self.wake.signal();
        }
        receive
    }
}

#[cfg(test)]
mod reply_tests {
    use super::{LARGE_REPLY_BYTES, ParsedLine, ReplyValue, parse_line};
    use desegnos_core::{Appearance, Project, Viewport};
    use serde_json::{Value, json};
    use std::sync::Arc;
    use uuid::Uuid;

    fn project() -> Project {
        let mut project = Project::new(
            "Typed workspace".into(),
            Viewport {
                width: 800,
                height: 600,
            },
            Appearance::Light,
        )
        .unwrap();
        for id in [1u128, 2] {
            let mut gif = b"GIF89a\x01\x00\x01\x00".to_vec();
            gif.extend_from_slice(&(id as u32).to_le_bytes());
            gif.push(b';');
            project.pictures.insert(
                Uuid::from_u128(id),
                desegnos_core::PictureData::from_bytes("image/gif", gif).unwrap(),
            );
        }
        project
    }

    fn padding() -> Value {
        json!([{"id": "p", "padding": "x".repeat(LARGE_REPLY_BYTES)}])
    }

    fn workspace(project: &Value, open_projects: Value) -> Value {
        json!({
            "project": project,
            "path": null,
            "dirty": true,
            "untitled": false,
            "canUndo": true,
            "canRedo": false,
            "history": {"canUndo": true, "undoLabel": "Edit", "redoLabel": null},
            "recovery": null,
            "recoveries": [],
            "recoveryError": null,
            "openProjects": open_projects,
            "anyDirty": true,
            "pointerStates": [],
            "canGenerateFromBrief": true,
            "jobId": "preview-job",
        })
    }

    fn line(project: &Value, open_projects: Value) -> String {
        let line = serde_json::to_string(&json!({
            "id": 7,
            "value": workspace(project, open_projects),
        }))
        .unwrap();
        assert!(line.len() >= LARGE_REPLY_BYTES);
        line
    }

    fn reply(line: &str) -> ReplyValue {
        match parse_line(line).unwrap() {
            ParsedLine::Reply(7, Ok(reply)) => reply,
            _ => panic!("expected a successful reply"),
        }
    }

    fn value(project: &Project) -> Value {
        serde_json::to_value(project).unwrap()
    }

    fn omitted(project: &Project) -> (Value, Vec<Uuid>) {
        let ids = project.pictures.keys().copied().collect::<Vec<_>>();
        let mut project = value(project);
        let fields = project.as_object_mut().unwrap();
        fields.remove("pictures");
        fields.insert("picturesOmitted".into(), json!(true));
        fields.insert("pictureIds".into(), json!(&ids));
        (project, ids)
    }

    #[test]
    fn large_direct_workspace_decodes_project_with_pictures() {
        let project = project();
        let open_projects = padding();
        let reply = reply(&line(&value(&project), open_projects.clone()));
        let ReplyValue::Workspace(reply) = reply else {
            panic!("large direct workspace should be typed");
        };
        assert_eq!(reply.project, project);
        assert_eq!(reply.picture_ids, None);
        assert_eq!(reply.metadata["project"], Value::Null);
        assert_eq!(reply.metadata["openProjects"], open_projects);
        assert_eq!(reply.metadata["canUndo"], true);
        assert_eq!(reply.metadata["dirty"], true);
        assert_eq!(reply.metadata["history"]["canUndo"], true);
        assert_eq!(reply.metadata["history"]["undoLabel"], "Edit");
        assert_eq!(reply.metadata["history"]["redoLabel"], Value::Null);
        assert_eq!(reply.metadata["recovery"], Value::Null);
        assert_eq!(reply.metadata["jobId"], "preview-job");
        assert_eq!(
            reply.project,
            serde_json::from_value::<Project>(value(&project)).unwrap()
        );
    }

    #[test]
    fn large_direct_workspace_carries_omitted_picture_ids() {
        let project = project();
        let (raw, ids) = omitted(&project);
        let open_projects = padding();
        let reply = reply(&line(&raw, open_projects.clone()));
        let ReplyValue::Workspace(reply) = reply else {
            panic!("a valid omitted reply must stay typed");
        };
        assert_eq!(reply.picture_ids, Some(ids.clone()));
        assert!(reply.project.pictures.is_empty());
        let mut expected = project.clone();
        expected.pictures.clear();
        assert_eq!(reply.project, expected);
        assert_eq!(reply.metadata["openProjects"], open_projects);

        let mut legacy = raw;
        let fields = legacy.as_object_mut().unwrap();
        fields.remove("picturesOmitted");
        fields.remove("pictureIds");
        assert_eq!(reply.project, serde_json::from_value(legacy).unwrap());
    }

    #[test]
    fn incomplete_sentinels_and_unknown_shapes_fall_back_to_values() {
        let project = project();
        let mut incomplete = value(&project);
        let fields = incomplete.as_object_mut().unwrap();
        fields.remove("pictures");
        fields.insert("picturesOmitted".into(), json!(true));
        assert!(matches!(
            reply(&line(&incomplete, padding())),
            ReplyValue::Value(_)
        ));

        let value = json!({
            "project": value(&project),
            "status": "saved",
        });
        let line = serde_json::to_string(&json!({"id": 7, "value": value})).unwrap();
        let ReplyValue::Value(value) = reply(&line) else {
            panic!("an uncertain workspace shape must use the legacy value");
        };
        assert_eq!(value["status"], "saved");
        assert!(value["project"]["pages"].is_array());
    }

    #[test]
    fn compact_embedded_and_null_workspace_replies_remain_generic() {
        let sample_project = value(&project());
        for value in [
            json!({
                "geometryDelta": {"projectId": Uuid::from_u128(9)},
                "metadata": {"project": sample_project, "openProjects": padding()},
            }),
            workspace(&Value::Null, json!([])),
        ] {
            let wire = serde_json::to_string(&json!({"id": 7, "value": value})).unwrap();
            let ReplyValue::Value(actual) = reply(&wire) else {
                panic!("an indirect workspace must remain generic");
            };
            assert_eq!(actual, value);
        }
    }

    #[test]
    fn saved_outcome_workspace_decodes_directly() {
        let expected = project();
        let (cached_project, ids) = omitted(&expected);
        let open_projects = json!([{"id": "saved-project"}]);
        let mut stripped = expected.clone();
        stripped.pictures.clear();
        for (project, expected, ids) in [
            (value(&expected), expected, None),
            (cached_project, stripped, Some(ids)),
        ] {
            let ws = workspace(&project, open_projects.clone());
            let wire = serde_json::to_string(&json!({
                "id": 7,
                "value": {"status": "saved", "workspace": ws},
            }))
            .unwrap();
            let ReplyValue::Saved(actual) = reply(&wire) else {
                panic!("saved outcome workspace should decode directly");
            };
            assert_eq!(actual.project, expected);
            assert_eq!(actual.picture_ids, ids);
            let mut metadata = ws;
            metadata["project"] = Value::Null;
            assert_eq!(actual.metadata, metadata);
        }
    }

    #[test]
    fn small_direct_workspace_preserves_pictures_and_metadata() {
        let expected = project();
        let (cached_project, ids) = omitted(&expected);
        let open_projects = json!([{"id": "small-project"}]);
        let mut stripped = expected.clone();
        stripped.pictures.clear();
        for (project, expected, ids) in [
            (value(&expected), expected, None),
            (cached_project, stripped, Some(ids)),
        ] {
            let workspace = workspace(&project, open_projects.clone());
            let wire = serde_json::to_string(&json!({"id": 7, "value": workspace})).unwrap();
            assert!(wire.len() < LARGE_REPLY_BYTES);
            let ReplyValue::Workspace(actual) = reply(&wire) else {
                panic!("small direct workspace should decode directly");
            };
            assert_eq!(actual.project, expected);
            assert_eq!(actual.picture_ids, ids);
            let mut metadata = workspace;
            metadata["project"] = Value::Null;
            assert_eq!(actual.metadata, metadata);
        }
    }

    #[test]
    fn small_marker_false_positives_keep_status_event_error_and_fallback() {
        let status = json!({"currentTab": "openProjects", "version": "1"});
        let wire = serde_json::to_string(&json!({"id": 7, "value": status})).unwrap();
        let ReplyValue::Value(actual) = reply(&wire) else {
            panic!("a status message must remain generic");
        };
        assert_eq!(actual, status);

        let mut incomplete = value(&project());
        incomplete.as_object_mut().unwrap().insert("picturesOmitted".into(), json!(true));
        let workspace = workspace(&incomplete, json!([]));
        let wire = serde_json::to_string(&json!({"id": 7, "value": workspace})).unwrap();
        let ReplyValue::Value(actual) = reply(&wire) else {
            panic!("the incomplete cache sentinel must fall back");
        };
        assert_eq!(actual, workspace);

        let event = serde_json::to_string(&json!({"event": "update-progress", "value": workspace})).unwrap();
        let Some(ParsedLine::Event(name, actual)) = parse_line(&event) else {
            panic!("a workspace-like event must remain an event");
        };
        assert_eq!(name, "update-progress");
        assert_eq!(actual, workspace);

        let error = json!({"kind": "command", "message": "failed"});
        let err = serde_json::to_string(&json!({"id": 7, "error": error, "value": workspace})).unwrap();
        let Some(ParsedLine::Reply(7, Err(actual))) = parse_line(&err) else {
            panic!("an error must take precedence over a value");
        };
        assert_eq!(actual, error);
    }

    #[test]
    fn event_lines_remain_events_on_the_large_path() {
        let line = serde_json::to_string(&json!({
            "event": "update-progress",
            "value": {"padding": "x".repeat(LARGE_REPLY_BYTES)},
        }))
        .unwrap();
        match parse_line(&line).unwrap() {
            ParsedLine::Event(name, value) => {
                assert_eq!(name, "update-progress");
                assert!(value["padding"].is_string());
            }
            _ => panic!("expected an event"),
        }
    }

    #[test]
    fn typed_project_decodes_single_pass_and_enforces_sentinels_and_unknown_fields() {
        use super::typed_project;
        use serde_json::value::RawValue;

        let full = project();
        let full_raw = RawValue::from_string(serde_json::to_string(&full).unwrap()).unwrap();
        let (decoded, ids) = typed_project(&full_raw).expect("full project should decode");
        assert_eq!(decoded, full);
        assert_eq!(ids, None);

        let (omitted_value, expected_ids) = omitted(&full);
        let omitted_raw =
            RawValue::from_string(serde_json::to_string(&omitted_value).unwrap()).unwrap();
        let (decoded, ids) = typed_project(&omitted_raw).expect("omitted project should decode");
        let mut stripped = full.clone();
        stripped.pictures.clear();
        assert_eq!(decoded, stripped);
        assert_eq!(ids, Some(expected_ids.clone()));

        let mut omitted_false = omitted_value.clone();
        omitted_false["picturesOmitted"] = json!(false);
        let raw = RawValue::from_string(serde_json::to_string(&omitted_false).unwrap()).unwrap();
        assert!(typed_project(&raw).is_none());

        let mut only_ids = value(&full);
        only_ids
            .as_object_mut()
            .unwrap()
            .insert("pictureIds".into(), json!(&expected_ids));
        let raw = RawValue::from_string(serde_json::to_string(&only_ids).unwrap()).unwrap();
        assert!(typed_project(&raw).is_none());

        let mut unknown = value(&full);
        unknown
            .as_object_mut()
            .unwrap()
            .insert("unexpectedField".into(), json!(1));
        let raw = RawValue::from_string(serde_json::to_string(&unknown).unwrap()).unwrap();
        assert!(typed_project(&raw).is_none());

        let dup_json = format!(
            "{{\"picturesOmitted\":true,\"picturesOmitted\":true,\"pictureIds\":{},{}",
            serde_json::to_string(&expected_ids).unwrap(),
            &serde_json::to_string(&stripped).unwrap()[1..],
        );
        let raw = RawValue::from_string(dup_json).unwrap();
        assert!(typed_project(&raw).is_none());
    }

    #[test]
    fn response_reader_wakes_signal_immediately_on_reply_event_and_eof() {
        use super::{Pending, WakeSignal, spawn_response_reader};
        use std::{
            io::{self, Read},
            sync::{Condvar, Mutex, mpsc},
            task::{Context, Poll, Wake, Waker},
            time::Duration,
        };

        struct ChannelReader {
            rx: mpsc::Receiver<Vec<u8>>,
            buf: Vec<u8>,
            pos: usize,
        }

        impl Read for ChannelReader {
            fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
                while self.pos >= self.buf.len() {
                    let Ok(chunk) = self.rx.recv() else {
                        return Ok(0);
                    };
                    self.buf = chunk;
                    self.pos = 0;
                }
                let n = out.len().min(self.buf.len() - self.pos);
                out[..n].copy_from_slice(&self.buf[self.pos..self.pos + n]);
                self.pos += n;
                Ok(n)
            }
        }

        #[derive(Default)]
        struct NotifyWaker {
            woken: Mutex<bool>,
            cv: Condvar,
        }

        impl NotifyWaker {
            fn reset(&self) {
                *self.woken.lock().unwrap() = false;
            }
            fn wait(&self, timeout: Duration) -> bool {
                let guard = self.woken.lock().unwrap();
                let (guard, _) = self
                    .cv
                    .wait_timeout_while(guard, timeout, |woken| !*woken)
                    .unwrap();
                *guard
            }
        }

        impl Wake for NotifyWaker {
            fn wake(self: Arc<Self>) {
                *self.woken.lock().unwrap() = true;
                self.cv.notify_all();
            }
            fn wake_by_ref(self: &Arc<Self>) {
                *self.woken.lock().unwrap() = true;
                self.cv.notify_all();
            }
        }

        let wake = Arc::new(WakeSignal::new());
        let notify = Arc::new(NotifyWaker::default());
        let waker = Waker::from(notify.clone());
        let mut cx = Context::from_waker(&waker);

        // Pre-signaled wakeup must not be lost before poll.
        wake.signal();
        assert_eq!(wake.poll(&mut cx), Poll::Ready(()));

        let (tx, rx) = mpsc::channel::<Vec<u8>>();
        let pending: Pending = Arc::default();
        let (event_tx, event_rx) = mpsc::channel();
        spawn_response_reader(
            ChannelReader {
                rx,
                buf: Vec::new(),
                pos: 0,
            },
            pending.clone(),
            event_tx,
            wake.clone(),
        )
        .unwrap();

        // 1. Reply arrival wakes the registered waker immediately.
        let (reply_tx, reply_rx) = mpsc::channel();
        pending.lock().unwrap().insert(1, reply_tx);
        notify.reset();
        assert_eq!(wake.poll(&mut cx), Poll::Pending);
        tx.send(b"{\"id\":1,\"value\":{\"ok\":true}}\n".to_vec())
            .unwrap();
        assert!(notify.wait(Duration::from_secs(2)), "reply did not wake GPUI");
        assert_eq!(wake.poll(&mut cx), Poll::Ready(()));
        let Ok(ReplyValue::Value(val)) = reply_rx.try_recv().unwrap() else {
            panic!("expected reply value");
        };
        assert_eq!(val["ok"], true);

        // 2. Event arrival wakes the registered waker immediately.
        notify.reset();
        assert_eq!(wake.poll(&mut cx), Poll::Pending);
        tx.send(b"{\"event\":\"update-progress\",\"value\":{\"pct\":50}}\n".to_vec())
            .unwrap();
        assert!(notify.wait(Duration::from_secs(2)), "event did not wake GPUI");
        assert_eq!(wake.poll(&mut cx), Poll::Ready(()));
        let (name, payload) = event_rx.try_recv().unwrap();
        assert_eq!(name, "update-progress");
        assert_eq!(payload["pct"], 50);

        // 3. Reader EOF drains pending waiters and wakes immediately.
        let (eof_tx, eof_rx) = mpsc::channel();
        pending.lock().unwrap().insert(2, eof_tx);
        notify.reset();
        assert_eq!(wake.poll(&mut cx), Poll::Pending);
        drop(tx);
        assert!(notify.wait(Duration::from_secs(2)), "EOF did not wake GPUI");
        assert_eq!(wake.poll(&mut cx), Poll::Ready(()));
        assert!(eof_rx.try_recv().unwrap().is_err());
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
    fn buffered_requests_keep_wire_bytes_and_do_not_retry_a_failed_write() {
        use super::{PictureCache, Request, write_request};
        use serde_json::json;
        use std::io::{self, Write};

        #[derive(Default)]
        struct Sink {
            bytes: Vec<u8>,
            writes: usize,
            fail_first: bool,
        }

        impl Write for Sink {
            fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
                self.writes += 1;
                if self.fail_first && self.writes == 1 {
                    return Err(io::ErrorKind::BrokenPipe.into());
                }
                self.bytes.extend_from_slice(bytes);
                Ok(bytes.len())
            }

            fn flush(&mut self) -> io::Result<()> {
                Ok(())
            }
        }

        for (size, ids) in [(4, 0), (4, 2000), (800_000, 3)] {
            let request = Request {
                id: 17,
                command: "get_app_settings",
                args: json!({"escape":"é\n\"","payload":"x".repeat(size)}),
                picture_cache: (ids > 0).then(|| PictureCache {
                    project_id: uuid::Uuid::from_u128(17),
                    picture_ids: (0..ids).map(uuid::Uuid::from_u128).collect(),
                }),
            };
            let mut expected = serde_json::to_vec(&request).unwrap();
            expected.push(b'\n');
            let mut sink = Sink::default();
            write_request(&mut sink, &request).unwrap();
            assert_eq!(sink.bytes, expected);
            if size < 128 * 1024 {
                assert_eq!(sink.writes, 1);
            }
            let mut broken = Sink {
                fail_first: true,
                ..Sink::default()
            };
            assert_eq!(
                write_request(&mut broken, &request).unwrap_err().kind(),
                io::ErrorKind::BrokenPipe
            );
            assert!(broken.bytes.is_empty());
            assert_eq!(broken.writes, 1);
        }
    }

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
            host: None,
            mock: None,
            input,
            child: Some(child),
            next: AtomicU64::new(1),
            pending: Pending::default(),
            wake: std::sync::Arc::new(super::WakeSignal::new()),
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
        if let Some(app) = self.host.take() {
            desegnos_desktop::shutdown_host(&app);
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
