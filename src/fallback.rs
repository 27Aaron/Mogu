//! Multi-stage fallback execution with structured, redacted diagnostics.

use std::future::Future;
use std::pin::Pin;

use crate::{Error, FallbackAttempt, Result};

type BoxFuture<'a, T> = Pin<Box<dyn Future<Output = Result<T>> + Send + 'a>>;
type StageFn<'a, T> = Box<dyn FnOnce() -> BoxFuture<'a, T> + Send + 'a>;

/// One named resolution strategy tried by [`run_fallback`].
pub struct FallbackStage<'a, T> {
    pub name: &'static str,
    pub used_cookie: bool,
    run: StageFn<'a, T>,
}

impl<'a, T> FallbackStage<'a, T> {
    /// Creates a fallback stage from an async closure.
    pub fn new<F, Fut>(name: &'static str, used_cookie: bool, func: F) -> Self
    where
        F: FnOnce() -> Fut + Send + 'a,
        Fut: Future<Output = Result<T>> + Send + 'a,
    {
        Self {
            name,
            used_cookie,
            run: Box::new(move || Box::pin(func())),
        }
    }
}

/// Returns whether `error` is definitive and should halt further fallback stages.
pub fn is_definitive_error(error: &Error) -> bool {
    matches!(
        error,
        Error::NotFound
            | Error::LoginRequired
            | Error::UnsupportedUrl
            | Error::UnsupportedContent(_)
            | Error::RateLimited
    )
}

/// Runs `stages` in order, returning the first success or a structured diagnostic error.
///
/// - Stops immediately when `should_stop(error)` returns `true`.
/// - When only one stage was attempted, returns its error directly.
/// - When multiple stages all fail, returns [`Error::FallbackExhausted`] containing
///   each stage name and its sanitized error display text.
pub async fn run_fallback<'a, T, S>(stages: Vec<FallbackStage<'a, T>>, should_stop: S) -> Result<T>
where
    S: Fn(&Error) -> bool,
{
    let mut attempts = Vec::with_capacity(stages.len());
    let mut single_error: Option<Error> = None;

    for stage in stages {
        let name = stage.name;
        let used_cookie = stage.used_cookie;
        match (stage.run)().await {
            Ok(value) => return Ok(value),
            Err(error) => {
                tracing::debug!(
                    event = "fallback_stage_failed",
                    stage = name,
                    used_cookie,
                    error = %error,
                    "fallback stage failed"
                );
                if should_stop(&error) {
                    return Err(error);
                }
                let stage_label = if used_cookie {
                    format!("{name} (cookie)")
                } else {
                    name.to_owned()
                };
                attempts.push(FallbackAttempt::new(stage_label, error.to_string()));
                single_error = Some(error);
            }
        }
    }

    if attempts.len() == 1
        && let Some(err) = single_error
    {
        return Err(err);
    }
    if attempts.is_empty() {
        return Err(Error::UpstreamChanged);
    }
    Err(Error::FallbackExhausted(attempts))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn recovers_on_second_stage() {
        let result = run_fallback(
            vec![
                FallbackStage::new("API", false, || async { Err(Error::UpstreamChanged) }),
                FallbackStage::new("HTML", true, || async { Ok(42_u32) }),
            ],
            is_definitive_error,
        )
        .await
        .expect("second stage succeeds");
        assert_eq!(result, 42);
    }

    #[tokio::test]
    async fn stops_immediately_on_definitive_error() {
        let called = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let called_clone = std::sync::Arc::clone(&called);
        let err = run_fallback(
            vec![
                FallbackStage::new("API", false, || async { Err::<(), _>(Error::NotFound) }),
                FallbackStage::new("HTML", false, move || async move {
                    called_clone.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                }),
            ],
            is_definitive_error,
        )
        .await
        .expect_err("definitive error");
        assert!(matches!(err, Error::NotFound));
        assert!(!called.load(std::sync::atomic::Ordering::SeqCst));
    }

    #[tokio::test]
    async fn returns_fallback_exhausted_when_multiple_stages_fail() {
        let err = run_fallback(
            vec![
                FallbackStage::new("API", false, || async {
                    Err::<(), _>(Error::Network("timeout".into()))
                }),
                FallbackStage::new("HTML", true, || async { Err(Error::UpstreamChanged) }),
            ],
            is_definitive_error,
        )
        .await
        .expect_err("exhausted");
        match err {
            Error::FallbackExhausted(attempts) => {
                assert_eq!(attempts.len(), 2);
                assert_eq!(attempts[0].stage, "API");
                assert_eq!(attempts[1].stage, "HTML (cookie)");
            }
            other => panic!("expected FallbackExhausted, got {other:?}"),
        }
    }
}
