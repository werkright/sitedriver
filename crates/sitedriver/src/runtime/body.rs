//! Reading a response body: capped in size, decoded by the charset its Content-Type names.

/// The largest answer a flow may read. Each answer is held several times (text, decoded tree, the string the
/// sandbox receives), outside the sandbox memory limit, so one huge feed could take the whole process.
pub(super) const MAX_RESPONSE: usize = 32 << 20;

pub(super) enum BodyError {
    TooLarge,
    /// The connection broke or the compression was cut off while the body came in, worth another attempt.
    Broken(reqwest::Error),
}

/// Reads the body up to `MAX_RESPONSE` and decodes it by the charset of its Content-Type, UTF-8 when none is named.
pub(super) async fn read_capped(mut res: reqwest::Response) -> Result<String, BodyError> {
    let charset = res
        .headers()
        .get(reqwest::header::CONTENT_TYPE)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.split(';').find_map(|p| p.trim().strip_prefix("charset=").map(|c| c.trim_matches('"').to_string())));
    let encoding = charset.and_then(|c| encoding_rs::Encoding::for_label(c.as_bytes())).unwrap_or(encoding_rs::UTF_8);
    if res.content_length().is_some_and(|n| n > MAX_RESPONSE as u64) {
        return Err(BodyError::TooLarge);
    }
    let mut body = Vec::new();
    while let Some(chunk) = res.chunk().await.map_err(BodyError::Broken)? {
        if body.len() + chunk.len() > MAX_RESPONSE {
            return Err(BodyError::TooLarge);
        }
        body.extend_from_slice(&chunk);
    }
    Ok(encoding.decode(&body).0.into_owned())
}
