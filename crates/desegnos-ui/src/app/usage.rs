//! Local usage log: which commands ran and how they ended, never what was typed.
//! Events are batched to the native `record_usage` command, mirroring the previous frontend.
use super::*;

const MAX_BATCH: usize = 200;
const REPEAT_WINDOW_MS: u64 = 10_000;
const FLUSH_INTERVAL: Duration = Duration::from_secs(5);
const MAX_NAME: usize = 80;
const MAX_DETAIL: usize = 200;

/// Reads and polling say nothing about what the user did, unless they fail.
pub(super) fn quiet(command: &str) -> bool {
    command.starts_with("get_")
        || command.starts_with("list_")
        || matches!(
            command,
            "autosave_project" | "record_usage" | "test_ai_access"
        )
}

fn clean(value: &str, limit: usize) -> Option<String> {
    let text = value
        .split_whitespace()
        .map(|word| {
            word.chars()
                .map(|c| if c.is_ascii_digit() { '#' } else { c })
                .collect::<String>()
        })
        .collect::<Vec<_>>()
        .join(" ");
    (!text.is_empty()).then(|| text.chars().take(limit).collect())
}

fn message(error: &str, limit: usize) -> Option<String> {
    let text = error.split_whitespace().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then(|| text.chars().take(limit).collect())
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct UsageEvent {
    pub t: u64,
    pub kind: &'static str,
    pub name: String,
    pub detail: Option<String>,
    pub count: Option<u32>,
    pub ms: Option<u64>,
    pub ok: Option<bool>,
}

impl UsageEvent {
    pub(super) fn json(&self) -> Value {
        let mut value = json!({"t":self.t,"kind":self.kind,"name":self.name});
        if let Some(detail) = &self.detail {
            value["detail"] = json!(detail);
        }
        if let Some(count) = self.count {
            value["count"] = json!(count);
        }
        if let Some(ms) = self.ms {
            value["ms"] = json!(ms);
        }
        if let Some(ok) = self.ok {
            value["ok"] = json!(ok);
        }
        value
    }
}

#[derive(Default)]
pub(super) struct Usage {
    queue: Vec<UsageEvent>,
}

impl Usage {
    pub(super) fn start(&mut self, now: u64) {
        self.queue.push(UsageEvent {
            t: now,
            kind: "session",
            name: "start".into(),
            detail: None,
            count: None,
            ms: None,
            ok: None,
        });
    }

    /// Record one finished host command. `elapsed` is its round trip in milliseconds.
    pub(super) fn command(
        &mut self,
        command: &str,
        args: &Value,
        elapsed: u64,
        ok: bool,
        error: Option<&str>,
        now: u64,
    ) {
        // The usage upload is transport, not an editor action.
        if command == "record_usage" || (ok && quiet(command)) {
            return;
        }
        let detail = if ok {
            args.get("command")
                .and_then(|value| value["type"].as_str())
                .and_then(|kind| clean(kind, MAX_DETAIL))
        } else {
            error.and_then(|error| message(error, MAX_DETAIL))
        };
        let ms = elapsed;
        if let Some(last) = self.queue.last_mut()
            && last.kind == "command"
            && last.name == command
            && last.detail == detail
            && last.ok == Some(ok)
            && now.saturating_sub(last.t) < REPEAT_WINDOW_MS
        {
            last.count = Some(last.count.unwrap_or(1) + 1);
            last.ms = Some(last.ms.unwrap_or(0).max(ms));
            return;
        }
        self.queue.push(UsageEvent {
            t: now,
            kind: "command",
            name: clean(command, MAX_NAME).unwrap_or_else(|| command.to_owned()),
            detail,
            count: None,
            ms: Some(ms),
            ok: Some(ok),
        });
    }

    pub(super) fn len(&self) -> usize {
        self.queue.len()
    }

    pub(super) fn take(&mut self) -> Vec<UsageEvent> {
        std::mem::take(&mut self.queue)
    }
}

pub(super) fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|duration| duration.as_millis().min(u128::from(u64::MAX)) as u64)
        .unwrap_or(0)
}

impl AppView {
    /// Send the queued events through the normal host call. Failures only reach the log.
    pub(super) fn flush_usage(&mut self, cx: &mut Context<Self>) {
        if self.pending.iter().any(|pending| pending.command == "record_usage") {
            return;
        }
        let events = self.usage.take();
        if events.is_empty() {
            return;
        }
        self.usage_flushed = Instant::now();
        self.invoke(
            "record_usage",
            json!({"events":events.iter().map(UsageEvent::json).collect::<Vec<_>>()}),
            cx,
        );
    }

    pub(super) fn usage_due(&self) -> bool {
        self.usage.len() > 0
            && (self.usage.len() >= MAX_BATCH || self.usage_flushed.elapsed() >= FLUSH_INTERVAL)
    }
}

#[cfg(test)]
mod tests {
    use super::{Usage, clean, message, quiet};

    fn args(kind: &str) -> serde_json::Value {
        serde_json::json!({"command":{"type":kind}})
    }

    #[test]
    fn quiet_reads_are_skipped_only_when_they_succeed() {
        assert!(quiet("get_workspace"));
        assert!(quiet("list_canvas_fonts"));
        assert!(quiet("autosave_project"));
        assert!(quiet("record_usage"));
        assert!(!quiet("edit_project"));
        let mut usage = Usage::default();
        usage.command("get_workspace", &args("edit_project"), 3, true, None, 1);
        assert_eq!(usage.len(), 0);
        usage.command("get_workspace", &args("edit_project"), 3, false, Some("No project is open."), 2);
        let event = &usage.take()[0];
        assert_eq!(event.kind, "command");
        assert_eq!(event.name, "get_workspace");
        assert_eq!(event.detail.as_deref(), Some("No project is open."));
        assert_eq!(event.ok, Some(false));
    }

    #[test]
    fn repeats_fold_into_one_event_with_a_count_and_the_longest_time() {
        let mut usage = Usage::default();
        for (now, elapsed) in [(1, 4), (2, 9), (3, 6)] {
            usage.command("edit_project", &args("nudge_elements"), elapsed, true, None, now);
        }
        let events = usage.take();
        assert_eq!(events.len(), 1);
        assert_eq!(events[0].count, Some(3));
        assert_eq!(events[0].ms, Some(9));
        assert_eq!(events[0].detail.as_deref(), Some("nudge_elements"));
        assert_eq!(events[0].ok, Some(true));
    }

    #[test]
    fn a_different_command_or_a_late_repeat_starts_a_new_event() {
        let mut usage = Usage::default();
        usage.command("edit_project", &args("nudge_elements"), 1, true, None, 1);
        usage.command("edit_project", &args("move_elements"), 1, true, None, 2);
        usage.command("edit_project", &args("move_elements"), 1, true, None, 12_001);
        assert_eq!(usage.len(), 3);
        assert_eq!(usage.take()[2].t, 12_001);
    }

    #[test]
    fn details_are_cleaned_numbered_and_shaped_like_the_host_contract() {
        assert_eq!(clean("Request 3\n  draft", 60).as_deref(), Some("Request # draft"));
        assert_eq!(message("Bad\n  thing 42", 200).as_deref(), Some("Bad thing 42"));
        assert_eq!(message(&"x".repeat(201), 200).map(|value| value.len()), Some(200));
        let mut usage = Usage::default();
        usage.start(7);
        usage.command("edit_project", &args("add_request"), 12, true, None, 8);
        let events = usage.take().iter().map(|event| event.json()).collect::<Vec<_>>();
        assert_eq!(
            events[0],
            serde_json::json!({"t":7,"kind":"session","name":"start"})
        );
        assert_eq!(
            events[1],
            serde_json::json!({"t":8,"kind":"command","name":"edit_project","detail":"add_request","ms":12,"ok":true})
        );
        assert_eq!(
            serde_json::to_value(&events[0]).unwrap()["kind"],
            serde_json::json!("session")
        );
    }
}
