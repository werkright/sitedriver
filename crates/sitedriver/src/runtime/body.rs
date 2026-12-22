//! Reading a response body with a size limit.

use http_body_util::{LengthLimitError, Limited};
use reqwest::{Body, Response};

/// The largest answer a flow may read. Each answer is held several times (text, decoded tree, the string the
/// sandbox receives), outside the sandbox memory limit, so one huge feed could take the whole process.
pub(super) const MAX_RESPONSE: usize = 32 << 20;

/// The body as text by the charset of its Content-Type.
pub(super) async fn read_capped(res: Response) -> reqwest::Result<String> {
    Response::from(http::Response::<Body>::from(res).map(|body| Body::wrap(Limited::new(body, MAX_RESPONSE)))).text().await.map_err(reqwest::Error::without_url)
}

pub(super) fn too_large(e: &reqwest::Error) -> bool {
    std::iter::successors(std::error::Error::source(e), |e| e.source()).any(|e| e.is::<LengthLimitError>())
}
