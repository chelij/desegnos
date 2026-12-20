use serde::Serialize;
use serde_json::Value;
use std::{
    any::{Any, TypeId},
    collections::HashMap,
    ops::Deref,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock, RwLock},
};

pub const APP_IDENTIFIER: &str = "io.github.chelij.desegnos";

static TOKIO_RUNTIME: OnceLock<tokio::runtime::Runtime> = OnceLock::new();

pub mod async_runtime {
    use super::TOKIO_RUNTIME;
    use std::future::Future;

    pub fn runtime() -> &'static tokio::runtime::Runtime {
        TOKIO_RUNTIME.get_or_init(|| {
            tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .thread_name("desegnos-host")
                .build()
                .expect("Desegnos could not start its async runtime")
        })
    }

    pub fn spawn<F>(future: F) -> tokio::task::JoinHandle<F::Output>
    where
        F: Future + Send + 'static,
        F::Output: Send + 'static,
    {
        runtime().spawn(future)
    }

    pub fn spawn_blocking<F, R>(f: F) -> tokio::task::JoinHandle<R>
    where
        F: FnOnce() -> R + Send + 'static,
        R: Send + 'static,
    {
        runtime().spawn_blocking(f)
    }

    pub fn block_on<F: Future>(future: F) -> F::Output {
        runtime().block_on(future)
    }
}

pub struct Event {
    payload: String,
}

impl Event {
    pub fn payload(&self) -> &str {
        &self.payload
    }
}

type EventListener = Box<dyn Fn(Event) + Send + Sync>;

struct HostInner {
    states: RwLock<HashMap<TypeId, Box<dyn Any + Send + Sync>>>,
    listeners: Mutex<HashMap<String, Vec<EventListener>>>,
    event_sink: Mutex<Option<std::sync::mpsc::Sender<(String, Value)>>>,
    event_wake: Mutex<Option<Arc<dyn Fn() + Send + Sync>>>,
}

#[derive(Clone)]
pub struct AppHandle {
    inner: Arc<HostInner>,
}

impl AppHandle {
    pub fn new() -> Self {
        Self {
            inner: Arc::new(HostInner {
                states: RwLock::new(HashMap::new()),
                listeners: Mutex::new(HashMap::new()),
                event_sink: Mutex::new(None),
                event_wake: Mutex::new(None),
            }),
        }
    }

    pub fn set_event_sink(
        &self,
        sender: std::sync::mpsc::Sender<(String, Value)>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) {
        *self.inner.event_sink.lock().unwrap_or_else(|e| e.into_inner()) = Some(sender);
        *self.inner.event_wake.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake);
    }

    pub fn push_ui_event(&self, name: &str, value: Value) -> bool {
        let sent = self
            .inner
            .event_sink
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
            .is_some_and(|tx| tx.send((name.to_owned(), value)).is_ok());
        if sent
            && let Some(wake) = self
                .inner
                .event_wake
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
        {
            wake();
        }
        sent
    }

    pub fn path(&self) -> PathResolver {
        PathResolver
    }

    pub fn dialog(&self) -> Dialog {
        Dialog
    }

    pub fn clipboard(&self) -> Clipboard {
        Clipboard
    }

    pub fn package_info(&self) -> PackageInfo {
        PackageInfo {
            version: env!("CARGO_PKG_VERSION"),
        }
    }

    pub fn webview_windows(&self) -> HashMap<String, ()> {
        HashMap::new()
    }

    pub fn exit(&self, code: i32) {
        std::process::exit(code);
    }

    #[cfg(target_os = "linux")]
    pub fn run_on_main_thread<F: FnOnce() + Send + 'static>(&self, f: F) -> Result<(), String> {
        if gtk::is_initialized() {
            gtk::glib::MainContext::default().invoke(f);
            if let Some(wake) = self
                .inner
                .event_wake
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
            {
                wake();
            }
            return Ok(());
        }
        static GTK_LOOP: OnceLock<Result<(), String>> = OnceLock::new();
        let ready = GTK_LOOP.get_or_init(|| {
            let (tx, rx) = std::sync::mpsc::sync_channel(1);
            std::thread::Builder::new()
                .name("desegnos-gtk-loop".into())
                .spawn(move || {
                    if let Err(err) = gtk::init() {
                        let _ = tx.send(Err(format!("GTK initialization failed: {err}")));
                        return;
                    }
                    let main_loop = gtk::glib::MainLoop::new(None, false);
                    let _ = tx.send(Ok(()));
                    main_loop.run();
                })
                .map_err(|err| format!("Couldn't start GTK event loop thread: {err}"))?;
            rx.recv()
                .map_err(|_| "GTK event loop thread exited before initializing.".to_owned())?
        });
        ready.clone()?;
        gtk::glib::MainContext::default().invoke(f);
        Ok(())
    }

    #[cfg(not(target_os = "linux"))]
    pub fn run_on_main_thread<F: FnOnce() + Send + 'static>(&self, f: F) -> Result<(), String> {
        f();
        Ok(())
    }
}

pub struct PackageInfo {
    pub version: &'static str,
}

pub struct State<'a, T: Send + Sync + 'static> {
    inner: Arc<T>,
    _marker: std::marker::PhantomData<&'a T>,
}

impl<T: Send + Sync + 'static> Clone for State<'_, T> {
    fn clone(&self) -> Self {
        Self {
            inner: self.inner.clone(),
            _marker: std::marker::PhantomData,
        }
    }
}

impl<T: Send + Sync + 'static> State<'_, T> {
    pub fn inner(&self) -> &T {
        &self.inner
    }
}

impl<T: Send + Sync + 'static> Deref for State<'_, T> {
    type Target = T;
    fn deref(&self) -> &Self::Target {
        &self.inner
    }
}

pub trait Manager {
    fn manage<T: Send + Sync + 'static>(&self, state: T) -> bool;
    fn state<T: Send + Sync + 'static>(&self) -> State<'_, T>;
    fn try_state<T: Send + Sync + 'static>(&self) -> Option<State<'_, T>>;
}

impl Manager for AppHandle {
    fn manage<T: Send + Sync + 'static>(&self, state: T) -> bool {
        let mut map = self.inner.states.write().unwrap_or_else(|e| e.into_inner());
        let id = TypeId::of::<T>();
        if map.contains_key(&id) {
            return false;
        }
        map.insert(id, Box::new(Arc::new(state)));
        true
    }

    fn state<T: Send + Sync + 'static>(&self) -> State<'_, T> {
        self.try_state::<T>()
            .unwrap_or_else(|| panic!("state {} is not managed", std::any::type_name::<T>()))
    }

    fn try_state<T: Send + Sync + 'static>(&self) -> Option<State<'_, T>> {
        let map = self.inner.states.read().unwrap_or_else(|e| e.into_inner());
        let boxed = map.get(&TypeId::of::<T>())?;
        let arc = boxed.downcast_ref::<Arc<T>>()?.clone();
        Some(State {
            inner: arc,
            _marker: std::marker::PhantomData,
        })
    }
}

pub trait Emitter {
    fn emit<S: Serialize>(&self, event: &str, payload: S) -> Result<(), String>;
}

impl Emitter for AppHandle {
    fn emit<S: Serialize>(&self, event: &str, payload: S) -> Result<(), String> {
        let value = serde_json::to_value(&payload).map_err(|e| e.to_string())?;
        let json_str = serde_json::to_string(&value).map_err(|e| e.to_string())?;
        let listeners = self.inner.listeners.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(handlers) = listeners.get(event) {
            for handler in handlers {
                handler(Event {
                    payload: json_str.clone(),
                });
            }
        }
        drop(listeners);
        if event == crate::updates::UPDATE_PROGRESS_EVENT {
            self.push_ui_event("update-progress", value);
        }
        Ok(())
    }
}

pub trait Listener {
    fn listen<F>(&self, event: &str, handler: F)
    where
        F: Fn(Event) + Send + Sync + 'static;
}

impl Listener for AppHandle {
    fn listen<F>(&self, event: &str, handler: F)
    where
        F: Fn(Event) + Send + Sync + 'static,
    {
        self.inner
            .listeners
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .entry(event.to_owned())
            .or_default()
            .push(Box::new(handler));
    }
}

pub struct PathResolver;

impl PathResolver {
    pub fn document_dir(&self) -> Result<PathBuf, String> {
        dirs::document_dir().ok_or_else(|| "Could not locate Documents folder.".into())
    }

    pub fn app_config_dir(&self) -> Result<PathBuf, String> {
        dirs::config_dir()
            .map(|d| d.join(APP_IDENTIFIER))
            .ok_or_else(|| "Could not locate config folder.".into())
    }

    pub fn app_local_data_dir(&self) -> Result<PathBuf, String> {
        dirs::data_local_dir()
            .map(|d| d.join(APP_IDENTIFIER))
            .ok_or_else(|| "Could not locate local data folder.".into())
    }

    pub fn app_data_dir(&self) -> Result<PathBuf, String> {
        dirs::data_dir()
            .map(|d| d.join(APP_IDENTIFIER))
            .ok_or_else(|| "Could not locate app data folder.".into())
    }
}

pub struct Clipboard;

impl Clipboard {
    pub fn write_text(&self, text: String) -> Result<(), String> {
        let mut clipboard = arboard::Clipboard::new().map_err(|e| e.to_string())?;
        clipboard.set_text(text).map_err(|e| e.to_string())
    }
}

pub struct FilePath(PathBuf);

impl FilePath {
    pub fn into_path(self) -> Result<PathBuf, String> {
        Ok(self.0)
    }
}

pub struct Dialog;

impl Dialog {
    pub fn file(&self) -> FileDialog {
        FileDialog(rfd::FileDialog::new())
    }

    pub fn message(&self, message: impl Into<String>) -> MessageDialog {
        MessageDialog {
            title: String::new(),
            message: message.into(),
            buttons: MessageDialogButtons::Ok,
        }
    }
}

pub struct FileDialog(rfd::FileDialog);

impl FileDialog {
    pub fn add_filter(self, name: impl Into<String>, extensions: &[&str]) -> Self {
        Self(self.0.add_filter(name, extensions))
    }

    pub fn set_file_name(self, name: impl Into<String>) -> Self {
        Self(self.0.set_file_name(name))
    }

    pub fn set_directory(self, path: impl AsRef<Path>) -> Self {
        Self(self.0.set_directory(path))
    }

    pub fn set_title(self, title: impl Into<String>) -> Self {
        Self(self.0.set_title(title))
    }

    pub fn blocking_pick_file(self) -> Option<FilePath> {
        self.0.pick_file().map(FilePath)
    }

    pub fn blocking_pick_files(self) -> Option<Vec<FilePath>> {
        self.0
            .pick_files()
            .map(|paths| paths.into_iter().map(FilePath).collect())
    }

    pub fn blocking_pick_folder(self) -> Option<FilePath> {
        self.0.pick_folder().map(FilePath)
    }

    pub fn blocking_save_file(self) -> Option<FilePath> {
        self.0.save_file().map(FilePath)
    }
}

pub enum MessageDialogButtons {
    Ok,
    OkCancelCustom(String, String),
}

pub struct MessageDialog {
    title: String,
    message: String,
    buttons: MessageDialogButtons,
}

impl MessageDialog {
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    pub fn buttons(mut self, buttons: MessageDialogButtons) -> Self {
        self.buttons = buttons;
        self
    }

    pub fn blocking_show(self) -> bool {
        let mut dialog = rfd::MessageDialog::new()
            .set_title(&self.title)
            .set_description(&self.message);
        dialog = match self.buttons {
            MessageDialogButtons::Ok => dialog.set_buttons(rfd::MessageButtons::Ok),
            MessageDialogButtons::OkCancelCustom(ok, cancel) => {
                dialog.set_buttons(rfd::MessageButtons::OkCancelCustom(ok, cancel))
            }
        };
        matches!(
            dialog.show(),
            rfd::MessageDialogResult::Ok | rfd::MessageDialogResult::Yes | rfd::MessageDialogResult::Custom(_)
        )
    }
}
