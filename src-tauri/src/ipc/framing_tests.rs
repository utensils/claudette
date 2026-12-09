//! Request-line framing: the 1 MiB cap and the authenticated ceiling.

use super::*;
use tokio::io::BufReader;

const TOKEN: &str = "abc123";

/// The CLI's wire form: token first, then the flattened request.
fn request_with_html(token: &str, html: &str) -> Vec<u8> {
    // A struct, like the CLI's: serde_json's map type sorts keys.
    #[derive(Serialize)]
    struct Wire<'a> {
        token: &'a str,
        id: u32,
        method: &'a str,
        params: serde_json::Value,
    }
    let mut line = serde_json::to_vec(&Wire {
        token,
        id: 1,
        method: "doc.publish",
        params: json!({ "html": html }),
    })
    .unwrap();
    line.push(b'\n');
    line
}

async fn read(bytes: &[u8], token: &str) -> (RequestLine, Vec<u8>) {
    let mut reader = BufReader::new(bytes);
    let mut line = Vec::new();
    let r = read_request_line(&mut reader, &mut line, token)
        .await
        .unwrap();
    (r, line)
}

#[tokio::test]
async fn a_five_megabyte_publish_with_the_token_is_read_whole() {
    // Worst case for JSON escaping: every byte a control character.
    let html = "\u{1}".repeat(claudette::documents::rules::MAX_HTML_BYTES);
    let bytes = request_with_html(TOKEN, &html);
    assert!(bytes.len() > 29_000_000);
    assert!(bytes.len() as u64 <= MAX_AUTHENTICATED_REQUEST_BYTES);
    let (r, line) = read(&bytes, TOKEN).await;
    assert_eq!(r, RequestLine::Line);
    assert_eq!(line, bytes);
    let req: TokenedRequest = serde_json::from_slice(line.trim_ascii()).unwrap();
    assert_eq!(
        req.request.params["html"].as_str().unwrap().len(),
        html.len()
    );
}

#[tokio::test]
async fn a_large_request_without_the_token_stops_at_the_small_limit() {
    let html = "a".repeat(2 * 1024 * 1024);
    for token in ["wrong", ""] {
        let (r, _) = read(&request_with_html(token, &html), TOKEN).await;
        assert_eq!(r, RequestLine::TooLong(MAX_REQUEST_BYTES));
    }
    // Not even JSON, just bytes with no newline.
    let (r, _) = read(&vec![b'x'; 2 * 1024 * 1024], TOKEN).await;
    assert_eq!(r, RequestLine::TooLong(MAX_REQUEST_BYTES));
}

#[tokio::test]
async fn the_authenticated_ceiling_holds_and_small_requests_are_unchanged() {
    let html = "a".repeat(MAX_AUTHENTICATED_REQUEST_BYTES as usize);
    let (r, _) = read(&request_with_html(TOKEN, &html), TOKEN).await;
    assert_eq!(r, RequestLine::TooLong(MAX_AUTHENTICATED_REQUEST_BYTES));

    let small = request_with_html("anything", "<p>x</p>");
    assert_eq!(read(&small, TOKEN).await, (RequestLine::Line, small));
    assert_eq!(read(b"", TOKEN).await.0, RequestLine::Closed);
}
