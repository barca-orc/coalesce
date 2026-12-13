use coalesce_effects::EffectsError;
use reqwest::{RequestBuilder, StatusCode};

pub(crate) async fn send_with_retry(
    build: impl Fn() -> RequestBuilder,
    method_label: &str,
) -> Result<reqwest::Response, EffectsError> {
    let mut last_err = None;
    for attempt in 0..4 {
        let res = build()
            .send()
            .await
            .map_err(|e| EffectsError::Vcs(e.to_string()));
        let res = match res {
            Ok(r) => r,
            Err(e) => {
                last_err = Some(e);
                if attempt < 3 {
                    tokio::time::sleep(std::time::Duration::from_millis(
                        200 * (attempt as u64 + 1),
                    ))
                    .await;
                }
                continue;
            }
        };
        let status = res.status();
        if status.is_success() || status == StatusCode::NOT_FOUND {
            return Ok(res);
        }
        if retryable_status(status) && attempt < 3 {
            tokio::time::sleep(std::time::Duration::from_millis(500 * (attempt as u64 + 1))).await;
            continue;
        }
        return Err(EffectsError::Vcs(format!(
            "GitHub {method_label}: {status}"
        )));
    }
    Err(last_err.unwrap_or_else(|| EffectsError::Vcs("GitHub request failed".into())))
}

fn retryable_status(status: StatusCode) -> bool {
    matches!(status.as_u16(), 429 | 500 | 502 | 503 | 504 | 408)
}
