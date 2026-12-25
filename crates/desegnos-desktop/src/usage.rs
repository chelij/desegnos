use serde::{Deserialize, Serialize};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

const MAX_EVENTS: usize = 500;
const MAX_DAY_BYTES: u64 = 2 * 1024 * 1024;
const KEEP_DAYS: i64 = 30;

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UsageKind {
    Click,
    Key,
    Typing,
    Command,
    Session,
}

#[derive(Clone, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UsageEvent {
    pub t: u64,
    pub kind: UsageKind,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub count: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ok: Option<bool>,
}

fn short(value: &str, limit: usize) -> bool {
    !value.is_empty() && value.chars().count() <= limit && !value.chars().any(char::is_control)
}

impl UsageEvent {
    fn valid(&self) -> bool {
        short(&self.name, 80) && self.detail.as_deref().is_none_or(|value| short(value, 200))
    }
}

fn date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    format!("{year:04}-{month:02}-{day:02}")
}

fn append(directory: &Path, today: i64, events: &[UsageEvent]) -> Result<(), String> {
    fs::create_dir_all(directory).map_err(|error| error.to_string())?;
    let path = directory.join(format!("{}.jsonl", date(today)));
    if fs::metadata(&path).is_ok_and(|metadata| metadata.len() > MAX_DAY_BYTES) {
        return Ok(());
    }
    let mut lines = String::new();
    for event in events {
        lines.push_str(&serde_json::to_string(event).map_err(|error| error.to_string())?);
        lines.push('\n');
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    options
        .open(&path)
        .and_then(|mut file| file.write_all(lines.as_bytes()))
        .map_err(|error| error.to_string())?;
    let oldest = date(today - KEEP_DAYS);
    for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.len() == 16 && name.ends_with(".jsonl") && name[..10] < *oldest {
            let _ = fs::remove_file(entry.path());
        }
    }
    Ok(())
}

fn sanitize_detail(detail: &str) -> Option<String> {
    let scrubbed = crate::crash_report::scrub_message(detail);
    if scrubbed == "<redacted>" || crate::crash_report::has_ambiguous_path_fragment(&scrubbed) {
        return None;
    }
    let collapsed = scrubbed.split_whitespace().collect::<Vec<_>>().join(" ");
    let bounded: String = collapsed.chars().take(200).collect();
    (!bounded.is_empty()).then_some(bounded)
}

fn sanitize_events(events: Vec<UsageEvent>, diagnostics_enabled: bool) -> Vec<UsageEvent> {
    events
        .into_iter()
        .map(|mut event| {
            if !diagnostics_enabled {
                if event.ok == Some(false) {
                    event.detail = None;
                }
            } else if let Some(detail) = event.detail.take() {
                event.detail = sanitize_detail(&detail);
            }
            event
        })
        .collect()
}

pub fn record_usage(
    data: crate::host::State<'_, crate::data_location::DataDirectory>,
    events: Vec<UsageEvent>,
) -> Result<(), crate::native_error::NativeFailure> {
    crate::native_error::NativeErrorKind::Command.run(|| -> Result<(), String> {
        if events.len() > MAX_EVENTS || !events.iter().all(UsageEvent::valid) {
            return Err("The usage record was not in the expected form.".into());
        }
        let today = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|error| error.to_string())?
            .as_secs() as i64
            / 86_400;
        let diagnostics_enabled = crate::project_location::is_diagnostics_enabled(data.path());
        let events = sanitize_events(events, diagnostics_enabled);
        let directory = data.path().join("usage");
        append(&directory, today, &events)
    })
}

include!(concat!(env!("OUT_DIR"), "/gpui_rpc_usage.rs"));

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_lines_and_retention() {
        assert_eq!(date(0), "1970-01-01");
        assert_eq!(date(20_747), "2026-10-21");
        let directory =
            std::env::temp_dir().join(format!("desegnos-usage-{}", uuid::Uuid::new_v4()));
        fs::create_dir_all(&directory).unwrap();
        fs::write(directory.join(format!("{}.jsonl", date(20_700))), "{}\n").unwrap();
        let event = UsageEvent {
            t: 1,
            kind: UsageKind::Click,
            name: "Generate".into(),
            detail: None,
            count: None,
            ms: None,
            ok: None,
        };
        assert!(event.valid());
        append(&directory, 20_747, &[event]).unwrap();
        let today = fs::read_to_string(directory.join("2026-10-21.jsonl")).unwrap();
        assert_eq!(
            today,
            "{\"t\":1,\"kind\":\"click\",\"name\":\"Generate\"}\n"
        );
        assert!(!directory.join(format!("{}.jsonl", date(20_700))).exists());
        assert!(
            serde_json::from_str::<UsageEvent>(r#"{"t":1,"kind":"typed-text","name":"x"}"#)
                .is_err()
        );
        let failure = UsageEvent {
            t: 1,
            kind: UsageKind::Command,
            name: "prepare_generation".into(),
            detail: Some("x".repeat(200)),
            count: None,
            ms: Some(12),
            ok: Some(false),
        };
        assert!(
            failure.valid(),
            "a failure reason of 200 characters is kept"
        );
        assert!(
            !UsageEvent {
                detail: Some("x".repeat(201)),
                ..failure
            }
            .valid()
        );
        fs::remove_dir_all(directory).unwrap();
    }

    #[test]
    fn failure_details_require_opt_in_and_scrub_paths_and_secrets() {
        let failure = UsageEvent {
            t: 1,
            kind: UsageKind::Command,
            name: "open_project".into(),
            detail: Some(
                "Could not open /home/alice/Clients/stealth-launch.desegnos or ./stealth-launch.desegnos with sk-test-secret12345"
                    .into(),
            ),
            count: None,
            ms: Some(12),
            ok: Some(false),
        };
        let off = sanitize_events(vec![failure], false);
        assert_eq!(off[0].detail, None);

        let failure_on = UsageEvent {
            t: 1,
            kind: UsageKind::Command,
            name: "open_project".into(),
            detail: Some(
                "Could not open /home/alice/Clients/stealth-launch.desegnos or ./stealth-launch.desegnos with sk-test-secret12345"
                    .into(),
            ),
            count: None,
            ms: Some(12),
            ok: Some(false),
        };
        let on = sanitize_events(vec![failure_on], true);
        let detail = on[0].detail.as_deref().unwrap();
        assert!(!detail.contains("stealth-launch"), "{detail}");
        assert!(!detail.contains("sk-test-secret12345"), "{detail}");
        assert!(detail.contains("<path>"), "{detail}");
        assert!(detail.contains("<key>"), "{detail}");

        for raw in [
            r#"Could not import "/tmp/Client Mockup/April Draft.desegnos""#,
            "Could not import /tmp/Client Mockup/April Draft.desegnos: missing",
            r#"Could not open "Client Mockup.desegnos""#,
            r"Could not import C:\Users\Alice Smith\Client Mockup\April Draft.desegnos",
            "Could not import /tmp/Designs for Print/Final Artwork.webp: missing",
            "Could not import Final Artwork for Print.webp: invalid image",
            "Could not open Client Mockup for Launch.desegnos: invalid format",
        ] {
            let event = UsageEvent {
                t: 2,
                kind: UsageKind::Command,
                name: "import_website_pages".into(),
                detail: Some(raw.into()),
                count: None,
                ms: Some(15),
                ok: Some(false),
            };
            assert_eq!(sanitize_events(vec![event.clone()], false)[0].detail, None);
            let detail = sanitize_events(vec![event], true)[0].detail.clone();
            if let Some(scrubbed) = &detail {
                for fragment in [
                    "Client", "Mockup", "April", "Draft", "Alice", "Smith", "Designs", "Print",
                    "Final", "Artwork", "Launch", ".webp",
                ] {
                    assert!(
                        !scrubbed.contains(fragment),
                        "usage detail leaked `{fragment}` from `{raw}` -> `{scrubbed}`"
                    );
                }
            }
        }
        let scrubbed_rel = UsageEvent {
            t: 3,
            kind: UsageKind::Command,
            name: "import_website_pages".into(),
            detail: Some("Failed at weird/Folder Name/Asset.webp without prefix".into()),
            count: None,
            ms: Some(15),
            ok: Some(false),
        };
        assert_eq!(
            sanitize_events(vec![scrubbed_rel], true)[0].detail.as_deref(),
            Some("Failed at <path> without prefix")
        );

        let ambiguous = UsageEvent {
            t: 4,
            kind: UsageKind::Command,
            name: "import_website_pages".into(),
            detail: Some(r"Failed at subdir\Folder Name without extension".into()),
            count: None,
            ms: Some(15),
            ok: Some(false),
        };
        assert_eq!(sanitize_events(vec![ambiguous], true)[0].detail, None);
    }
}
