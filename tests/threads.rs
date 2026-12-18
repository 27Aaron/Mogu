use mogu::{PlatformId, ThreadsResolver};

#[test]
fn extracts_threads_share_text_without_network_access() {
    let url = mogu::threads::extract_share_url("https://www.threads.net/@zuck/post/C8abc123")
        .expect("threads url");
    assert_eq!(url.as_str(), "https://www.threads.com/@zuck/post/C8abc123");
}

#[tokio::test]
#[ignore = "requires network access to threads.com and THREADS_URL"]
async fn resolves_threads_sample() {
    let url = std::env::var("THREADS_URL").expect("set THREADS_URL");
    let resolver = ThreadsResolver::new().expect("resolver");
    let post = resolver.resolve_text(&url).await.expect("resolve threads");
    assert_eq!(post.platform, PlatformId::Threads);
}
