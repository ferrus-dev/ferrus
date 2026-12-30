//! Tests for what a server says when it does not answer.

use super::*;
use crate::{bridge::Secret, nano::config::Access};

fn client(url: &str) -> ModelClient {
    let mut config = config(url);
    config.access = Access {
        key: Some(Secret("fixture-key".into())),
        ..Access::default()
    };
    ModelClient::new(config).unwrap()
}

async fn refusal(reply: Reply) -> ProviderError {
    let (url, server) = server(vec![reply]).await;
    let mut provider = client(&url);
    let error = match provider.start(request()).await {
        Err(error) => error,
        Ok(()) => provider.next_event().await.unwrap_err(),
    };
    server.await.unwrap();
    error
}

fn says(status: u16, headers: &'static str, body: &str) -> Reply {
    let mut reply = Reply::failure(status, "");
    reply.headers = headers;
    reply.body = body.into();
    reply
}

#[tokio::test]
async fn the_server_says_whether_to_ask_again() {
    let body = r#"{"error":{"message":"No"}}"#;
    for (status, headers, retryable) in [
        (429, "", true),
        // A limit of the spending does not pass with the next request.
        (429, "x-should-retry: false\r\n", false),
        (503, "x-should-retry: false\r\n", false),
        (400, "", false),
        (400, "x-should-retry: true\r\n", true),
    ] {
        let error = refusal(says(status, headers, body)).await;
        assert_eq!(error.retryable, retryable, "{status} {headers}");
    }
}

#[tokio::test]
async fn the_reason_of_a_refusal_is_for_the_user_alone() {
    let id = "x-request-id: req_1\r\n";
    let body = r#"{"error":{"message":"fixture-key may not\n use tools"}}"#;
    for status in [400, 401, 429, 503] {
        let error = refusal(says(status, id, body)).await;
        let why = error.why().unwrap();
        assert_eq!(
            why,
            "The server says: [API key] may not use tools (request req_1)"
        );
        let logged = format!("{error:?}");
        assert!(!logged.contains("may not") && !logged.contains("req_1"));
    }

    let long = format!(r#"{{"error":"{}"}}"#, "x".repeat(5000));
    let why = refusal(says(400, "", &long)).await.why().unwrap();
    assert!(why.ends_with("x...") && why.len() < 1100);
    // The page of a proxy says nothing to a reader.
    let page = refusal(says(502, "", "<html>Bad gateway</html>")).await;
    assert!(page.why().is_none() && page.retryable);
}

#[tokio::test]
async fn an_answer_that_fails_on_the_way_has_a_reason_too() {
    let wire = "data: {\"error\":{\"message\":\"The model crashed\"}}\n\n";
    let error = refusal(Reply::stream(wire)).await;
    assert_eq!(error.diagnostic, Some(ProviderDiagnostic::EventStream));
    let why = error.why().unwrap();
    assert_eq!(why, "The server says: The model crashed");

    let page = says(200, "Content-Type: text/html\r\n", "secret");
    let error = refusal(page).await;
    let diagnostic = Some(ProviderDiagnostic::UnexpectedContentType);
    assert_eq!(error.diagnostic, diagnostic);
    assert_eq!(
        error.why().as_deref(),
        Some("the answer is not an event stream")
    );
}
