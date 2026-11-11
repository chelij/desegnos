//! Inherited-pipe transport for the native GPUI frontend. No network command listener.
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};
use tauri::{Listener, Manager};

include!(concat!(env!("OUT_DIR"), "/gpui_dispatch.rs"));

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Request {
    id: u64,
    command: String,
    #[serde(default)]
    args: Value,
}

pub fn start(app: tauri::AppHandle) {
    app.listen(crate::updates::UPDATE_PROGRESS_EVENT, |event| {
        if let Ok(value) = serde_json::from_str::<Value>(event.payload()) {
            let mut output = std::io::stdout().lock();
            let _ = serde_json::to_writer(
                &mut output,
                &json!({"event":"update-progress","value":value}),
            );
            let _ = output.write_all(b"\n");
            let _ = output.flush();
        }
    });
    std::thread::Builder::new()
        .name("gpui-native-requests".into())
        .spawn(move || {
            let input = std::io::stdin();
            let mut reader=input.lock();
            let mut graceful=false;
            loop {
                let mut bytes=Vec::new();
                if (&mut reader).take(64*1024*1024+1).read_until(b'\n',&mut bytes).unwrap_or(0)==0 {break;}
                if bytes.len() > 64 * 1024 * 1024 {
                    break;
                }
                let Ok(request) = serde_json::from_slice::<Request>(&bytes) else {
                    break;
                };
                if request.command == "__quit" {
                    graceful=true;
                    break;
                }
                let app = app.clone();
                tauri::async_runtime::spawn(async move {
                    let result=if request.command=="__status"{Ok(json!({"editorWebviews":app.webview_windows().len(),"dataDirectory":app.state::<crate::data_location::DataDirectory>().path()}))}else{dispatch(&app,&request.command,&request.args).await};
                    let reply = match result {
                        Ok(value) => json!({"id":request.id,"value":value}),
                        Err(error) => json!({"id":request.id,"error":error}),
                    };
                    let mut output = std::io::stdout().lock();
                    let _ = serde_json::to_writer(&mut output, &reply);
                    let _ = output.write_all(b"\n");
                    let _ = output.flush();
                });
            }
            if !graceful{let _=crate::crash_report::record_frontend_crash(app.state(),"The GPUI editor stopped unexpectedly.".into(),"The editor connection closed without a shutdown request.".into());}
            crate::shutdown::finish(&app);
            app.exit(0);
        })
        .expect("the native request reader must start");
}
