use desegnos_core::Project;
use serde::{
    Deserialize, Serialize, Serializer,
    ser::{Error as _, Impossible, SerializeStruct},
};
use serde_json::{Value, json};
use std::{
    cell::RefCell,
    io::{BufRead, Read, Write},
};
use crate::host::{AppHandle, Listener, Manager};
use std::any::Any;
use std::sync::{Mutex, OnceLock};
use uuid::Uuid;

include!(concat!(env!("OUT_DIR"), "/gpui_dispatch.rs"));

#[derive(Clone, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub(crate) struct PictureCache {
    project_id: Uuid,
    picture_ids: Vec<Uuid>,
}

impl PictureCache {
    fn matches(&self, project: &Project) -> bool {
        self.project_id == project.id && self.picture_ids.iter().eq(project.pictures.keys())
    }
}

thread_local! {
    static PICTURE_CACHE: RefCell<Option<PictureCache>> = const { RefCell::new(None) };
}

struct PictureScope(Option<PictureCache>);

impl Drop for PictureScope {
    fn drop(&mut self) {
        PICTURE_CACHE.set(self.0.take());
    }
}

fn encode_reply<T: Serialize>(
    id: u64,
    value: T,
    cache: Option<PictureCache>,
) -> serde_json::Result<Vec<u8>> {
    #[derive(Serialize)]
    struct Success<T> {
        id: u64,
        value: T,
    }

    let _scope = PictureScope(PICTURE_CACHE.replace(cache));
    let mut bytes = serde_json::to_vec(&Success { id, value })?;
    bytes.push(b'\n');
    Ok(bytes)
}

pub(crate) fn serialize_workspace_project<S: Serializer>(
    project: &Option<Project>,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let Some(project) = project else {
        return serializer.serialize_none();
    };
    PICTURE_CACHE.with_borrow(|cache| match cache {
        Some(cache) if cache.matches(project) => {
            project.serialize(WithoutPictures(serializer, &cache.picture_ids))
        }
        _ => project.serialize(serializer),
    })
}

struct WithoutPictures<'a, S>(S, &'a [Uuid]);
struct ProjectStruct<'a, S>(S, &'a [Uuid]);

macro_rules! non_struct {
    ($($method:ident($($arg:ident : $ty:ty),*) -> $result:ty;)*) => {$(
        fn $method(self, $(_: $ty),*) -> Result<$result, Self::Error> {
            Err(Self::Error::custom(concat!("Expected a project struct, got ", stringify!($method))))
        }
    )*};
}

impl<'a, S: Serializer> Serializer for WithoutPictures<'a, S> {
    type Ok = S::Ok;
    type Error = S::Error;
    type SerializeSeq = Impossible<S::Ok, S::Error>;
    type SerializeTuple = Impossible<S::Ok, S::Error>;
    type SerializeTupleStruct = Impossible<S::Ok, S::Error>;
    type SerializeTupleVariant = Impossible<S::Ok, S::Error>;
    type SerializeMap = Impossible<S::Ok, S::Error>;
    type SerializeStruct = ProjectStruct<'a, S::SerializeStruct>;
    type SerializeStructVariant = Impossible<S::Ok, S::Error>;

    fn serialize_struct(
        self,
        name: &'static str,
        len: usize,
    ) -> Result<Self::SerializeStruct, Self::Error> {
        Ok(ProjectStruct(
            self.0.serialize_struct(name, len + 1)?,
            self.1,
        ))
    }

    non_struct! {
        serialize_bool(value: bool) -> Self::Ok;
        serialize_i8(value: i8) -> Self::Ok;
        serialize_i16(value: i16) -> Self::Ok;
        serialize_i32(value: i32) -> Self::Ok;
        serialize_i64(value: i64) -> Self::Ok;
        serialize_u8(value: u8) -> Self::Ok;
        serialize_u16(value: u16) -> Self::Ok;
        serialize_u32(value: u32) -> Self::Ok;
        serialize_u64(value: u64) -> Self::Ok;
        serialize_f32(value: f32) -> Self::Ok;
        serialize_f64(value: f64) -> Self::Ok;
        serialize_char(value: char) -> Self::Ok;
        serialize_str(value: &str) -> Self::Ok;
        serialize_bytes(value: &[u8]) -> Self::Ok;
        serialize_none() -> Self::Ok;
        serialize_unit() -> Self::Ok;
        serialize_unit_struct(name: &'static str) -> Self::Ok;
        serialize_unit_variant(name: &'static str, variant_index: u32, variant: &'static str) -> Self::Ok;
        serialize_seq(len: Option<usize>) -> Self::SerializeSeq;
        serialize_tuple(len: usize) -> Self::SerializeTuple;
        serialize_tuple_struct(name: &'static str, len: usize) -> Self::SerializeTupleStruct;
        serialize_tuple_variant(name: &'static str, variant_index: u32, variant: &'static str, len: usize) -> Self::SerializeTupleVariant;
        serialize_map(len: Option<usize>) -> Self::SerializeMap;
        serialize_struct_variant(name: &'static str, variant_index: u32, variant: &'static str, len: usize) -> Self::SerializeStructVariant;
    }

    fn serialize_some<T: ?Sized + Serialize>(self, _: &T) -> Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom("Expected a project struct, got some"))
    }

    fn serialize_newtype_struct<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: &T,
    ) -> Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom(
            "Expected a project struct, got newtype",
        ))
    }

    fn serialize_newtype_variant<T: ?Sized + Serialize>(
        self,
        _: &'static str,
        _: u32,
        _: &'static str,
        _: &T,
    ) -> Result<Self::Ok, Self::Error> {
        Err(Self::Error::custom(
            "Expected a project struct, got variant",
        ))
    }

    fn is_human_readable(&self) -> bool {
        self.0.is_human_readable()
    }
}

impl<S: SerializeStruct> SerializeStruct for ProjectStruct<'_, S> {
    type Ok = S::Ok;
    type Error = S::Error;

    fn serialize_field<T: ?Sized + Serialize>(
        &mut self,
        key: &'static str,
        value: &T,
    ) -> Result<(), Self::Error> {
        if key == "pictures" {
            self.0.serialize_field("picturesOmitted", &true)?;
            self.0.serialize_field("pictureIds", self.1)
        } else {
            self.0.serialize_field(key, value)
        }
    }

    fn skip_field(&mut self, key: &'static str) -> Result<(), Self::Error> {
        self.0.skip_field(key)
    }

    fn end(self) -> Result<Self::Ok, Self::Error> {
        self.0.end()
    }
}

fn requires_full_pictures(command: &str) -> bool {
    matches!(
        command,
        "get_workspace"
            | "open_project"
            | "open_recent_project"
            | "new_untitled_project"
            | "switch_project"
            | "recover_project"
            | "restore_version"
            | "switch_alternative"
            | "delete_alternative"
            | "close_project"
            | "__close_project"
            | "resolve_save_conflict"
    )
}

fn flush_reply(bytes: &[u8]) -> std::io::Result<()> {
    let mut output = std::io::stdout().lock();
    output.write_all(bytes)?;
    output.flush()
}

static ACTIVE_APP: OnceLock<Mutex<Option<AppHandle>>> = OnceLock::new();

pub(crate) fn register_event_app(app: &AppHandle) {
    let slot = ACTIVE_APP.get_or_init(|| Mutex::new(None));
    *slot.lock().unwrap_or_else(|e| e.into_inner()) = Some(app.clone());
}

fn emit_ui_or_stdout(event: &str, value: Value) {
    if let Some(slot) = ACTIVE_APP.get()
        && let Some(app) = slot.lock().unwrap_or_else(|e| e.into_inner()).as_ref()
        && app.push_ui_event(event, value.clone())
    {
        return;
    }
    #[cfg(not(test))]
    if let Ok(mut bytes) = serde_json::to_vec(&json!({
        "event": event,
        "value": value,
    })) {
        bytes.push(b'\n');
        let _ = flush_reply(&bytes);
    }
    #[cfg(test)]
    let _ = (event, value);
}

pub(crate) fn notify_inline_edit_status(project_id: Uuid, owner: Option<Uuid>, working: bool) {
    emit_ui_or_stdout(
        "inline-edit-updated",
        json!({
            "projectId": project_id,
            "owner": owner,
            "working": working,
        }),
    );
}

pub(crate) fn notify_project_checkpoint(project_id: Uuid, error: Option<&str>) {
    emit_ui_or_stdout(
        "project-checkpoint-updated",
        json!({"projectId": project_id, "error": error}),
    );
}

pub enum InProcessReply {
    Value(Value),
    Workspace {
        metadata: Value,
        project: Project,
    },
    Saved {
        metadata: Value,
        project: Project,
    },
}

pub(crate) enum ReplyContext {
    Stdio {
        id: u64,
        pictures: Option<PictureCache>,
    },
    Direct(std::sync::mpsc::Sender<Result<InProcessReply, Value>>),
}

impl ReplyContext {
    pub(crate) fn send<T: Serialize + 'static>(self, value: T) -> Result<(), Value> {
        match self {
            Self::Stdio { id, pictures } => {
                let encode = encode_reply(id, value, pictures)
                    .map_err(|error| json!({"kind":"command","message":error.to_string()}))?;
                flush_reply(&encode)
                    .map_err(|error| json!({"kind":"command","message":error.to_string()}))
            }
            Self::Direct(tx) => {
                let reply = direct_reply_from_any(value)?;
                let _ = tx.send(Ok(reply));
                Ok(())
            }
        }
    }
}

fn workspace_view_to_reply(
    mut view: crate::workspace::WorkspaceView,
    saved: bool,
) -> Result<InProcessReply, Value> {
    if let Some(project) = view.project.take() {
        let metadata = serde_json::to_value(&view)
            .map_err(|error| json!({"kind":"command","message":error.to_string()}))?;
        Ok(if saved {
            InProcessReply::Saved { metadata, project }
        } else {
            InProcessReply::Workspace { metadata, project }
        })
    } else {
        let val = serde_json::to_value(&view)
            .map_err(|error| json!({"kind":"command","message":error.to_string()}))?;
        Ok(if saved {
            InProcessReply::Value(json!({"status": "saved", "workspace": val}))
        } else {
            InProcessReply::Value(val)
        })
    }
}

fn direct_reply_from_any<T: Serialize + 'static>(value: T) -> Result<InProcessReply, Value> {
    let mut boxed: Box<dyn Any> = Box::new(value);
    boxed = match boxed.downcast::<crate::workspace::WorkspaceView>() {
        Ok(view) => return workspace_view_to_reply(*view, false),
        Err(b) => b,
    };
    boxed = match boxed.downcast::<crate::workspace::SaveProjectOutcome>() {
        Ok(saved) => match *saved {
            crate::workspace::SaveProjectOutcome::Saved { workspace } => {
                return workspace_view_to_reply(*workspace, true);
            }
            other => {
                let val = serde_json::to_value(&other)
                    .map_err(|error| json!({"kind":"command","message":error.to_string()}))?;
                return Ok(InProcessReply::Value(val));
            }
        },
        Err(b) => b,
    };
    boxed = match boxed.downcast::<crate::workspace::GeometryEditView>() {
        Ok(geom) => match *geom {
            crate::workspace::GeometryEditView::Full(view) => {
                return workspace_view_to_reply(view, false);
            }
            other => {
                let val = serde_json::to_value(&other)
                    .map_err(|error| json!({"kind":"command","message":error.to_string()}))?;
                return Ok(InProcessReply::Value(val));
            }
        },
        Err(b) => b,
    };
    let val = serde_json::to_value(boxed.downcast::<T>().expect("exact type").as_ref())
        .map_err(|error| json!({"kind":"command","message":error.to_string()}))?;
    Ok(InProcessReply::Value(val))
}

pub fn dispatch_in_process(
    app: AppHandle,
    command: String,
    args: Value,
    on_reply: impl FnOnce(Result<InProcessReply, Value>) + Send + 'static,
) {
    crate::host::async_runtime::spawn(async move {
        let (tx, rx) = std::sync::mpsc::channel();
        let reply = ReplyContext::Direct(tx);
        let result = if command == "__status" {
            reply.send(json!({
                "editorWebviews": 0,
                "dataDirectory": app.state::<crate::data_location::DataDirectory>().path()
            }))
        } else {
            dispatch(&app, &command, &args, reply).await
        };
        let final_reply = match result {
            Ok(()) => rx.try_recv().unwrap_or_else(|_| {
                Err(json!({"kind":"command","message":"Command finished without a reply."}))
            }),
            Err(error) => Err(error),
        };
        on_reply(final_reply);
    });
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Request {
    id: u64,
    command: String,
    #[serde(default)]
    args: Value,
    #[serde(default)]
    picture_cache: Option<PictureCache>,
}

enum RpcLine {
    Empty,
    Quit,
    Request(Request),
    Invalid(Vec<u8>),
}

fn parse_rpc_line(bytes: &[u8]) -> RpcLine {
    if bytes.iter().all(u8::is_ascii_whitespace) {
        return RpcLine::Empty;
    }
    match serde_json::from_slice::<Request>(bytes) {
        Ok(request) if request.command == "__quit" => RpcLine::Quit,
        Ok(request) => RpcLine::Request(request),
        Err(_) => {
            let id = serde_json::from_slice::<Value>(bytes)
                .ok()
                .and_then(|value| value.get("id").cloned())
                .unwrap_or(Value::Null);
            let mut reply = serde_json::to_vec(&json!({
                "id": id,
                "error": {"kind": "command", "message": "Invalid command payload."},
            }))
            .unwrap_or_else(|_| b"{\"id\":null,\"error\":{\"kind\":\"command\",\"message\":\"Invalid command payload.\"}}".to_vec());
            reply.push(b'\n');
            RpcLine::Invalid(reply)
        }
    }
}

pub fn run_blocking(app: AppHandle) {
    register_event_app(&app);
    app.listen(crate::updates::UPDATE_PROGRESS_EVENT, |event| {
        if let Ok(value) = serde_json::from_str::<Value>(event.payload())
            && let Ok(mut bytes) =
                serde_json::to_vec(&json!({"event":"update-progress","value":value}))
        {
            bytes.push(b'\n');
            let _ = flush_reply(&bytes);
        }
    });
    let input = std::io::stdin();
    let mut reader = input.lock();
    let mut graceful = false;
    let mut bytes = Vec::new();
    loop {
        if bytes.capacity() > 128 * 1024 {
            bytes = Vec::new();
        }
        bytes.clear();
        if (&mut reader).take(64 * 1024 * 1024 + 1).read_until(b'\n', &mut bytes).unwrap_or(0) == 0
            || bytes.len() > 64 * 1024 * 1024
        {
            break;
        }
        let request = match parse_rpc_line(&bytes) {
            RpcLine::Empty => continue,
            RpcLine::Quit => {
                graceful = true;
                break;
            }
            RpcLine::Invalid(reply) => {
                let _ = flush_reply(&reply);
                continue;
            }
            RpcLine::Request(request) => request,
        };
        let app = app.clone();
        crate::host::async_runtime::spawn(async move {
            let id = request.id;
            let reply = ReplyContext::Stdio {
                id,
                pictures: if requires_full_pictures(&request.command) {
                    None
                } else {
                    request.picture_cache
                },
            };
            let result = if request.command == "__status" {
                reply.send(json!({"editorWebviews":app.webview_windows().len(),
                    "dataDirectory":app.state::<crate::data_location::DataDirectory>().path()}))
            } else {
                dispatch(&app, &request.command, &request.args, reply).await
            };
            if let Err(error) = result
                && let Ok(mut bytes) = serde_json::to_vec(&json!({"id":id,"error":error}))
            {
                bytes.push(b'\n');
                let _ = flush_reply(&bytes);
            }
        });
    }
    drop(bytes);
    if !graceful {
        let _ = crate::crash_report::record_frontend_crash(
            app.state(),
            "The GPUI editor stopped unexpectedly.".into(),
            "The editor connection closed without a shutdown request.".into(),
        );
    }
    crate::shutdown::finish(&app);
}

#[cfg(test)]
mod tests {
    use super::*;
    use desegnos_core::{Appearance, Viewport};

    #[derive(Serialize)]
    struct Workspace<'a> {
        #[serde(serialize_with = "serialize_test_project")]
        project: &'a Option<Project>,
    }

    fn serialize_test_project<S: Serializer>(
        project: &&Option<Project>,
        serializer: S,
    ) -> Result<S::Ok, S::Error> {
        serialize_workspace_project(project, serializer)
    }

    fn project() -> Option<Project> {
        let mut project = Project::new(
            "Wire".into(),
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
        Some(project)
    }

    fn decoded(project: &Option<Project>, cache: Option<PictureCache>) -> Value {
        let bytes = encode_reply(7, Workspace { project }, cache).unwrap();
        assert_eq!(bytes.last(), Some(&b'\n'));
        let obj: Value = serde_json::from_slice(&bytes).unwrap();
        assert_eq!(obj["id"], 7);
        obj["value"]["project"].clone()
    }

    #[test]
    fn repeat_picture_reply_replaces_only_the_cache_field() {
        let project = project();
        let p = project.as_ref().unwrap();
        let ids: Vec<_> = p.pictures.keys().copied().collect();
        let mut expected = serde_json::to_value(p).unwrap();
        let fields = expected.as_object_mut().unwrap();
        fields.remove("pictures");
        fields.insert("picturesOmitted".into(), json!(true));
        fields.insert("pictureIds".into(), json!(ids));
        let cache = PictureCache {
            project_id: p.id,
            picture_ids: ids,
        };
        assert_eq!(decoded(&project, Some(cache)), expected);
        assert_eq!(
            serde_json::to_value(Workspace { project: &project }).unwrap()["project"],
            serde_json::to_value(p).unwrap(),
            "ordinary serialization never omits pictures after a private reply"
        );
    }

    #[test]
    fn full_reply_used_when_project_or_asset_keys_differ() {
        let project = project();
        let p = project.as_ref().unwrap();
        let ids: Vec<_> = p.pictures.keys().copied().collect();
        let expected = serde_json::to_value(p).unwrap();
        let options = [
            None,
            Some(PictureCache {
                project_id: Uuid::nil(),
                picture_ids: ids.clone(),
            }),
            Some(PictureCache {
                project_id: p.id,
                picture_ids: ids[..1].to_vec(),
            }),
            Some(PictureCache {
                project_id: p.id,
                picture_ids: ids.into_iter().rev().collect(),
            }),
        ];
        for cache in options {
            assert_eq!(decoded(&project, cache), expected);
        }
        assert!(decoded(&None, None).is_null());
        for command in [
            "new_untitled_project",
            "open_project",
            "switch_project",
            "get_workspace",
        ] {
            assert!(requires_full_pictures(command));
        }
    }

    #[test]
    fn in_process_workspace_reply_moves_project_without_retaining_base64() {
        let dir = std::env::temp_dir().join(format!("desegnos-inproc-{}", Uuid::new_v4()));
        std::fs::create_dir_all(&dir).unwrap();
        let app = AppHandle::new();
        let workspace = crate::workspace::Workspace::initialize(&app, dir.clone()).unwrap();
        let project = project().unwrap();
        let expected_id = project.id;
        let expected_picture_count = project.pictures.len();
        let mut view = workspace.view();
        view.project = Some(project);
        let reply = direct_reply_from_any(view).expect("in-process workspace reply");
        match reply {
            InProcessReply::Workspace { metadata, project } => {
                assert_eq!(project.id, expected_id);
                assert_eq!(project.pictures.len(), expected_picture_count);
                assert!(metadata["project"].is_null());
                for picture in project.pictures.values() {
                    assert_eq!(picture.retained_data_uri_len(), 0);
                }
            }
            _ => panic!("expected InProcessReply::Workspace"),
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn malformed_and_unknown_field_requests_return_error_frames_without_aborting_session() {
        assert!(matches!(parse_rpc_line(b"\n"), RpcLine::Empty));

        match parse_rpc_line(b"{not-json\n") {
            RpcLine::Invalid(bytes) => {
                let parsed: Value = serde_json::from_slice(&bytes).unwrap();
                assert!(parsed["id"].is_null());
                assert_eq!(parsed["error"]["kind"], "command");
            }
            _ => panic!("expected invalid RPC frame"),
        }

        match parse_rpc_line(br#"{"id":7,"command":"get_app_settings","extra":true}"#) {
            RpcLine::Invalid(bytes) => {
                let parsed: Value = serde_json::from_slice(&bytes).unwrap();
                assert_eq!(parsed["id"], 7);
                assert_eq!(parsed["error"]["kind"], "command");
            }
            _ => panic!("expected invalid RPC frame"),
        }

        match parse_rpc_line(br#"{"id":8,"command":"get_app_settings","args":{}}"#) {
            RpcLine::Request(req) => {
                assert_eq!(req.id, 8);
                assert_eq!(req.command, "get_app_settings");
            }
            _ => panic!("expected valid request after bad lines"),
        }

        assert!(matches!(
            parse_rpc_line(br#"{"id":9,"command":"__quit"}"#),
            RpcLine::Quit
        ));
    }
}
