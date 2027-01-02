use quote::ToTokens;
use std::{env, fs, path::PathBuf};

fn main() {
    #[cfg(windows)]
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("windows") {
        let rc = "../desegnos-desktop/windows/app-icon.rc";
        println!("cargo:rerun-if-changed={rc}");
        println!("cargo:rerun-if-changed=../desegnos-desktop/icons/icon.ico");
        embed_resource::compile_for(rc, ["desegnos"], embed_resource::NONE)
            .manifest_required()
            .expect("embed Desegnos Windows icon");
    }
    println!("cargo:rerun-if-changed=commands.txt");
    let list = fs::read_to_string("commands.txt").expect("commands.txt must be readable");
    let paths: Vec<&str> = list
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty())
        .collect();
    let out = PathBuf::from(env::var("OUT_DIR").expect("cargo sets OUT_DIR"));
    generate_gpui_dispatch(&paths, &out);
}

fn generate_gpui_dispatch(paths: &[&str], out: &std::path::Path) {
    let mut by_module = std::collections::BTreeMap::<String, Vec<String>>::new();
    for path in paths {
        let (module, name) = path.rsplit_once("::").expect("qualified command");
        by_module
            .entry(module.into())
            .or_default()
            .push(name.into());
    }
    let mut dispatch = String::from(
        "async fn dispatch(app: &crate::host::AppHandle, name: &str, args: &serde_json::Value, reply: ReplyContext) -> Result<(), serde_json::Value> { match name {\n",
    );
    for (module, names) in by_module {
        let source = format!("src/{module}.rs");
        println!("cargo:rerun-if-changed={source}");
        let file = syn::parse_file(&fs::read_to_string(&source).unwrap()).unwrap();
        let mut generated = String::new();
        for name in names {
            let function = file
                .items
                .iter()
                .find_map(|item| match item {
                    syn::Item::Fn(f) if f.sig.ident == name => Some(f),
                    _ => None,
                })
                .expect("registered function");
            let mut declarations = String::new();
            let mut arguments = vec![];
            for input in &function.sig.inputs {
                let syn::FnArg::Typed(input) = input else {
                    panic!("command receiver")
                };
                let syn::Pat::Ident(pattern) = input.pat.as_ref() else {
                    panic!("command argument")
                };
                let ident = pattern.ident.to_string();
                let ty = input.ty.to_token_stream().to_string();
                let short = match input.ty.as_ref() {
                    syn::Type::Path(p) => p.path.segments.last().unwrap().ident.to_string(),
                    _ => String::new(),
                };
                if short == "AppHandle" {
                    arguments.push("app.clone()".into());
                } else if matches!(
                    short.as_str(),
                    "State"
                        | "WorkspaceState"
                        | "SettingsState"
                        | "InlineHistoryState"
                        | "InlineState"
                        | "ExportState"
                        | "SiteState"
                        | "IdentityState"
                        | "ImportState"
                        | "McpState"
                ) {
                    arguments.push("crate::host::Manager::state(app)".into());
                } else {
                    let mut camel = String::new();
                    let mut upper = false;
                    for c in ident.chars() {
                        if c == '_' {
                            upper = true;
                        } else if upper {
                            camel.push(c.to_ascii_uppercase());
                            upper = false;
                        } else {
                            camel.push(c);
                        }
                    }
                    declarations.push_str(&format!("let {ident}: {ty}=serde_json::from_value(args.get({camel:?}).or_else(||args.get({ident:?})).cloned().unwrap_or(serde_json::Value::Null)).map_err(|e|serde_json::json!({{\"kind\":\"command\",\"message\":format!(\"Invalid {{}}: {{}}\",{camel:?},e)}}))?;\n"));
                    arguments.push(ident);
                }
            }
            let wait = if function.sig.asyncness.is_some() {
                ".await"
            } else {
                ""
            };
            let result = match &function.sig.output {
                syn::ReturnType::Type(_, t) => match t.as_ref() {
                    syn::Type::Path(p) => ["Result", "NativeResult"]
                        .contains(&p.path.segments.last().unwrap().ident.to_string().as_str()),
                    _ => false,
                },
                _ => false,
            };
            let unwrap = if result {
                ".map_err(|e|serde_json::to_value(e).unwrap_or_else(|_|serde_json::json!({\"kind\":\"command\",\"message\":\"The operation failed.\"})))?"
            } else {
                ""
            };
            generated.push_str(&format!("pub(crate) async fn __gpui_rpc_{name}(app: &crate::host::AppHandle,args: &serde_json::Value,reply: crate::native_rpc::ReplyContext)->Result<(),serde_json::Value>{{let _=(app,args);{declarations} reply.send({name}({}){wait}{unwrap})}}\n",arguments.join(",")));
            dispatch.push_str(&format!(
                "{name:?}=>crate::{module}::__gpui_rpc_{name}(app,args,reply).await,\n"
            ));
        }
        fs::write(out.join(format!("gpui_rpc_{module}.rs")), generated).unwrap();
    }
    dispatch.push_str("_=>Err(serde_json::json!({\"kind\":\"command\",\"message\":\"Unknown native operation.\"}))}}\n");
    fs::write(out.join("gpui_dispatch.rs"), dispatch).unwrap();
}
