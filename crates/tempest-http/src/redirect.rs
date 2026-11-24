use hyper::{
    HeaderMap, Method, StatusCode,
    header::{
        AUTHORIZATION, CONTENT_LENGTH, CONTENT_TYPE, COOKIE, HOST, LOCATION, PROXY_AUTHORIZATION,
        TRANSFER_ENCODING,
    },
};
use url::Url;

use crate::{HttpError, RedirectPolicy, ResolvedRequest, resolve::normalize_url};

pub(crate) fn follow(
    request: &mut ResolvedRequest,
    status: StatusCode,
    headers: &HeaderMap,
    hops: usize,
) -> Result<Option<Url>, HttpError> {
    let RedirectPolicy::Follow { max } = request.options.redirects else {
        return Ok(None);
    };
    if !matches!(
        status,
        StatusCode::MOVED_PERMANENTLY
            | StatusCode::FOUND
            | StatusCode::SEE_OTHER
            | StatusCode::TEMPORARY_REDIRECT
            | StatusCode::PERMANENT_REDIRECT
    ) {
        return Ok(None);
    }
    if hops >= max {
        return Err(HttpError::RedirectLimit { max });
    }
    let location = headers
        .get(LOCATION)
        .and_then(|value| value.to_str().ok())
        .filter(|value| !value.is_empty() && !value.contains(char::is_whitespace))
        .ok_or(HttpError::InvalidRedirectLocation)?;
    let location = request
        .url
        .join(location)
        .map_err(|_| HttpError::InvalidRedirectLocation)?;
    let location =
        normalize_url(location.as_str()).map_err(|_| HttpError::InvalidRedirectLocation)?;
    if request.url.scheme() == "https" && location.scheme() == "http" {
        return Err(HttpError::RedirectDowngrade);
    }
    if request.url.origin() != location.origin() {
        request.headers.retain(|(name, _)| {
            name != AUTHORIZATION && name != PROXY_AUTHORIZATION && name != COOKIE && name != HOST
        });
        request.tls.client_cert = None;
        request.tls.client_key = None;
    }
    if status == StatusCode::SEE_OTHER
        || (request.method == Method::POST
            && matches!(status, StatusCode::MOVED_PERMANENTLY | StatusCode::FOUND))
    {
        request.method = Method::GET;
        request.body = Default::default();
        request.headers.retain(|(name, _)| {
            name != CONTENT_LENGTH && name != CONTENT_TYPE && name != TRANSFER_ENCODING
        });
    }
    request.url = location.clone();
    Ok(Some(location))
}
