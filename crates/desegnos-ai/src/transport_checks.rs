use super::*;
use crate::{
    ModelPricing, ReasoningEffort,
    inline_agent::{AgentTurnResponse, run_tool_turn},
};
use serde_json::json;
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::{TcpListener, TcpStream},
    task::JoinHandle,
};

struct TurnFixture {
    header: String,
    json: Value,
}
async fn read_turn(socket: &mut TcpStream) -> TurnFixture {
    let mut bytes = Vec::new();
    let mut block = [0; 1024];
    let (body_at, length, header) = loop {
        let read = socket.read(&mut block).await.unwrap();
        assert!(read > 0);
        bytes.extend(&block[..read]);
        if let Some(split) = bytes.windows(4).position(|win| win == b"\r\n\r\n") {
            let header = std::str::from_utf8(&bytes[..split])
                .unwrap()
                .to_ascii_lowercase();
            let length: usize = header
                .lines()
                .find_map(|line| line.strip_prefix("content-length: "))
                .unwrap()
                .parse()
                .unwrap();
            break (split + 4, length, header);
        }
    };
    while bytes.len() < body_at + length {
        let read = socket.read(&mut block).await.unwrap();
        assert!(read > 0);
        bytes.extend(&block[..read]);
    }
    TurnFixture {
        header,
        json: serde_json::from_slice(&bytes[body_at..body_at + length]).unwrap(),
    }
}

struct Reply(&'static str, &'static str, String);
async fn fixture(replies: Vec<Reply>) -> (String, JoinHandle<Vec<TurnFixture>>) {
    let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let handle = tokio::spawn(async move {
        let mut requests = Vec::new();
        for Reply(status, content_type, body) in replies {
            let (mut socket, _) = tokio::time::timeout(Duration::from_secs(5), listener.accept())
                .await
                .unwrap()
                .unwrap();
            requests.push(read_turn(&mut socket).await);
            socket.write_all(format!(
                "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nConnection: close\r\nRetry-After: 0\r\n\r\n",
                body.len(),
            ).as_bytes()).await.unwrap();
            // Exercise SSE over fragmented reads, rather than only assembler calls.
            let split = body.len() / 2;
            socket.write_all(&body.as_bytes()[..split]).await.unwrap();
            tokio::task::yield_now().await;
            socket.write_all(&body.as_bytes()[split..]).await.unwrap();
        }
        requests
    });
    (format!("http://{address}/v1"), handle)
}

fn event(value: Value) -> String {
    format!("data: {value}\r\n\r\n")
}
fn chat_reply(tool: bool, usage: Value) -> Reply {
    let mut body = if tool {
        event(json!({"usage":{},"choices":[{"delta":{"tool_calls":[
            {"index":0,"id":"first","function":{"name":"read_","arguments":"{\"x\":"},"extra_content":{"google":{"thought_signature":"opaque_exact"}}},
            {"index":1,"id":"second","function":{"name":"inspect","arguments":"{}"}}
        ]}}]}))
            + &event(json!({"choices":[{"delta":{"tool_calls":[
            {"index":0,"function":{"name":"code","arguments":"1}"}}
        ]},"finish_reason":"tool_calls"}]}))
    } else {
        event(json!({"choices":[{"delta":{"content":"Réponse 🌷"},"finish_reason":"stop"}]}))
    };
    body += &event(json!({"choices":[],"usage":usage}));
    body += "data: [DONE]\r\n\r\n";
    Reply("200 OK", "Text/Event-Stream; charset=utf-8", body)
}
async fn tool_turn(
    provider: ProviderId,
    settings: &ProviderSettings,
    messages: &[Value],
) -> std::result::Result<AgentTurnResponse, String> {
    let key = ApiKey::new("test_credential_not_real".into()).unwrap();
    let tools =
        [json!({"type":"function","function":{"name":"read_code","parameters":{"type":"object"}}})];
    run_tool_turn(
        provider,
        settings,
        &key,
        "ses_fixture",
        messages,
        &tools,
        &CancellationToken::new(),
    )
    .await
}
#[tokio::test]
async fn loopback_tool_wire_matrix_and_gemini_signature_replay() {
    let matrix = [
        (
            ProviderId::Openai,
            "o1-mini",
            "max_completion_tokens",
            Some("medium"),
        ),
        (
            ProviderId::Openai,
            "o3",
            "max_completion_tokens",
            Some("medium"),
        ),
        (
            ProviderId::Openai,
            "o4-mini",
            "max_completion_tokens",
            Some("medium"),
        ),
        (
            ProviderId::Openai,
            "gpt-5-mini",
            "max_completion_tokens",
            Some("medium"),
        ),
        (ProviderId::Openai, "gpt-4o", "max_tokens", None),
        (ProviderId::Google, "gemini-3", "max_tokens", Some("medium")),
        (
            ProviderId::Openrouter,
            "openai/gpt-5",
            "max_tokens",
            Some("medium"),
        ),
        (
            ProviderId::Openrouter,
            "meta-llama/llama-3",
            "max_tokens",
            None,
        ),
        (
            ProviderId::Deepseek,
            "deepseek-flash",
            "max_tokens",
            Some("high"),
        ),
        (ProviderId::Deepseek, "deepseek-chat", "max_tokens", None),
        (ProviderId::Local, "o3", "max_tokens", None),
        (ProviderId::Custom, "gpt-5-mini", "max_tokens", None),
    ];
    for (provider, model, token_field, effort) in matrix {
        let messages = [json!({"role":"user","content":"Test"})];
        let usage = if provider == ProviderId::Google {
            json!({"prompt_tokens":16,"completion_tokens":4,"total_tokens":28})
        } else {
            json!({"prompt_tokens":16,"completion_tokens":4,"total_tokens":20})
        };
        let mut responses = vec![chat_reply(true, usage)];
        if provider == ProviderId::Google {
            responses.push(chat_reply(
                false,
                json!({"prompt_tokens":16,"completion_tokens":4,"total_tokens":28,
                    "completion_tokens_details":{"reasoning_tokens":8}}),
            ));
        }
        let (endpoint, server) = fixture(responses).await;
        let settings = ProviderSettings {
            endpoint: Some(endpoint),
            reasoning_effort: ReasoningEffort::Medium,
            max_output_tokens: 512,
            model: model.into(),
            ..provider.defaults()
        };
        let reply = tool_turn(provider, &settings, &messages).await.unwrap();
        let output_tokens = if provider == ProviderId::Google { 12 } else { 4 };
        let expected_usage = Some(TokenUsage {
            input_tokens: 16,
            output_tokens,
            total_tokens: 16 + output_tokens,
        });
        assert_eq!(reply.usage, expected_usage, "{provider:?}");
        assert_eq!(reply.tool_calls.len(), 2);
        assert_eq!(reply.tool_calls[0].arguments, "{\"x\":1}");
        if provider == ProviderId::Google {
            let response = tool_turn(provider, &settings, &[messages[0].clone(),
                json!({"role":"assistant","tool_calls":reply.tool_calls.iter().map(|call| {
                    let mut result = json!({"id":call.id,"type":"function","function":{
                        "name":call.name,"arguments":call.arguments}});
                    if let Some(extra) = &call.extra_content { result["extra_content"] = extra.clone(); }
                    result
                }).collect::<Vec<_>>()}),
                json!({"role":"tool","tool_call_id":"first","content":"{}"}),
            ]).await.unwrap();
            assert_eq!(response.content.as_deref(), Some("Réponse 🌷"));
            assert_eq!(response.usage, expected_usage);
        }
        let requests = server.await.unwrap();
        assert!(requests[0].header.starts_with("post /v1/chat/completions "));
        assert!(
            requests[0]
                .header
                .contains("authorization: bearer test_credential_not_real")
        );
        assert_eq!(requests[0].json[token_field], 512, "{model}");
        let other = if token_field == "max_tokens" {
            "max_completion_tokens"
        } else {
            "max_tokens"
        };
        assert!(requests[0].json.get(other).is_none(), "{model}");
        assert_eq!(
            requests[0].json["reasoning_effort"].as_str(),
            effort,
            "{model}"
        );
        if provider == ProviderId::Google {
            assert_eq!(
                requests[1].json["messages"][1]["tool_calls"][0]["extra_content"]["google"]["thought_signature"],
                "opaque_exact"
            );
            assert!(
                requests[1].json["messages"][1]["tool_calls"][1]
                    .get("extra_content")
                    .is_none()
            );
        }
    }
}

#[tokio::test]
async fn shared_transport_retries_429_and_503_redacts_and_streams_anthropic_usage() {
    let reply = event(
        json!({"type":"message_start","message":{"usage":{"input_tokens":12,"cache_creation_input_tokens":8,"cache_read_input_tokens":20,"output_tokens":0}}}),
    ) + &event(
        json!({"type":"content_block_start","index":0,"content_block":{"type":"tool_use","id":"tool_1","name":"read_code","input":{}}}),
    ) + &event(
        json!({"type":"content_block_delta","index":0,"delta":{"type":"input_json_delta","partial_json":"{\"tab\":\"css\"}"}}),
    ) + &event(json!({"type":"content_block_stop","index":0}))
        + &event(
            json!({"type":"message_delta","delta":{"stop_reason":"tool_use"},"usage":{"output_tokens":7}}),
        )
        + &event(json!({"type":"message_stop"}));
    let (endpoint, server) = fixture(vec![
        Reply("429 Too Many Requests", "application/json", "{}".into()),
        Reply("503 Service Unavailable", "application/json", "{}".into()),
        Reply("200 OK", "text/event-stream", reply),
    ])
    .await;
    let settings = ProviderSettings {
        endpoint: Some(endpoint),
        ..ProviderId::Anthropic.defaults()
    };
    let reply = tool_turn(
        ProviderId::Anthropic,
        &settings,
        &[json!({"role":"user","content":"Test"})],
    )
    .await
    .unwrap();
    assert_eq!(
        reply.usage,
        Some(TokenUsage {
            input_tokens: 40,
            output_tokens: 7,
            total_tokens: 47
        })
    );
    assert_eq!(reply.tool_calls[0].arguments, "{\"tab\":\"css\"}");
    let requests = server.await.unwrap();
    assert_eq!(requests.len(), 3);
    for request in &requests {
        assert_eq!(request.json, requests[0].json);
        assert!(request.header.starts_with("post /v1/messages "));
        assert!(
            request
                .header
                .contains("x-api-key: test_credential_not_real")
        );
        assert!(!request.header.contains("authorization:"));
    }

    for (status, repeats) in [("401 Unauthorized", 1), ("503 Service Unavailable", 3)] {
        let (endpoint, server) = fixture((0..repeats).map(|_| Reply(status, "application/json",
            json!({"error":{"message":"test_credential_not_real Bearer generic_secret_fixture_42"}}).to_string()
        )).collect()).await;
        let settings = ProviderSettings {
            endpoint: Some(endpoint),
            ..ProviderId::Custom.defaults()
        };
        let error = tool_turn(ProviderId::Custom, &settings, &[])
            .await
            .unwrap_err();
        assert!(
            !error.contains("test_credential_not_real")
                && !error.contains("generic_secret_fixture_42")
        );
        assert_eq!(server.await.unwrap().len(), repeats);
    }
}

#[test]
fn spend_gate_accounts_usable_tokens_flat_fees_and_free_models() {
    let configured = |cap, input, output, request| ProviderSettings {
        spending_limit_usd: cap,
        pricing: Some(ModelPricing {
            model: "mock".into(),
            input_usd_per_million: input,
            output_usd_per_million: output,
            request_usd: request,
            ..Default::default()
        }),
        model: "mock".into(),
        ..ProviderSettings::default()
    };
    let metered = configured(0.01, 10.0, 10.0, 0.0);
    let mut ledger = LlmSpend::new(&metered);
    assert!(ledger.stop_before("the first step").is_none());
    ledger.record(
        chat_usage(&json!({"usage":{
            "prompt_tokens":600,"completion_tokens":200,"total_tokens":1000
        }}))
        .unwrap(),
    );
    assert_eq!(ledger.usage().total_tokens, 1000);
    assert!(
        ledger
            .stop_before("the final preview check")
            .unwrap()
            .contains("reached")
    );
    let mut lost = LlmSpend::new(&metered);
    lost.record(None);
    assert!(
        lost.stop_before("the next AI step")
            .unwrap()
            .contains("did not report token usage")
    );
    let mut explicit_zero = LlmSpend::new(&metered);
    explicit_zero
        .record(chat_usage(&json!({"usage":{"prompt_tokens":0,"completion_tokens":0}})).unwrap());
    assert!(
        explicit_zero
            .stop_before("the final preview check")
            .is_none()
    );
    assert!(chat_usage(&json!({"usage":{"prompt_tokens":900}})).is_err());
    for invalid_total in [json!(999), json!(1000.5), json!("1000")] {
        assert!(
            chat_usage(&json!({"usage":{
                "prompt_tokens":600,"completion_tokens":400,"total_tokens":invalid_total
            }}))
            .is_err()
        );
    }

    let flat = configured(0.01, 0.0, 0.0, 0.006);
    let mut ledger = LlmSpend::new(&flat);
    ledger.record(None);
    assert!(ledger.stop_before("the next AI step").is_none());
    ledger.record(None);
    assert!(
        ledger
            .stop_before("the next AI step")
            .unwrap()
            .contains("$0.0120")
    );

    let catalogued = ProviderSettings {
        model: "mock".into(),
        ..Default::default()
    };
    let model = crate::ModelInfo {
        id: "mock".into(),
        input_usd_per_million: 10.0,
        ..Default::default()
    };
    let mut ledger = LlmSpend::for_model(&catalogued, Some(&model));
    ledger.record(None);
    assert!(
        ledger
            .stop_before("the final preview check")
            .unwrap()
            .contains("did not report token usage")
    );

    for settings in [configured(0.0, 0.0, 0.0, 0.0), ProviderId::Local.defaults()] {
        let mut ledger = LlmSpend::new(&settings);
        ledger.record(None);
        assert!(ledger.stop_before("the final preview check").is_none());
    }

    let sub_cent = configured(0.0025, 0.0, 0.0, 0.003);
    let mut ledger = LlmSpend::new(&sub_cent);
    ledger.record(None);
    let stop = ledger.stop_before("variation 2").unwrap();
    assert!(
        stop.contains("$0.0025") && !stop.contains("$0.00 "),
        "sub-cent spending limit must display exact precision, got: {stop}"
    );
    let sub_cent_missing = configured(0.0025, 10.0, 10.0, 0.0);
    let mut lost_sub_cent = LlmSpend::new(&sub_cent_missing);
    lost_sub_cent.record(None);
    let missing_stop = lost_sub_cent.stop_before("variation 2").unwrap();
    assert!(
        missing_stop.contains("$0.0025") && !missing_stop.contains("$0.00 "),
        "sub-cent missing-usage stop must display exact precision, got: {missing_stop}"
    );
}

#[test]
fn authenticated_custom_endpoint_cannot_downgrade_to_non_loopback_http() {
    for target in [
        "http://127.0.0.1.attacker.invalid/v1",
        "http://localhost.attacker.invalid/v1",
        "http://remote.invalid/v1",
        "http://localhost@remote.invalid/v1",
        "https://user:password@remote.invalid/v1",
    ] {
        assert!(
            crate::providers::validated_endpoint(target).is_err(),
            "{target}"
        );
    }
    for target in [
        "http://localhost:2345/v1",
        "http://[::1]:2345/v1",
        "https://proxy.invalid/subpath",
    ] {
        assert!(
            crate::providers::validated_endpoint(target).is_ok(),
            "{target}"
        );
    }
}
