//! A flow reaches the world only through `ctx`: hostile flows must stay inside the SES sandbox and its limits.

use sitedriver::journal::Journaling;
use sitedriver::runner::Site;
use sitedriver::runtime::{Host, Outcome, Tidy};
use std::collections::HashSet;
use std::path::Path;
use std::rc::Rc;

async fn run(flow: &str) -> Outcome {
    let site = Site::load(&Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/sandbox/site.yml"), flow).unwrap();
    let shared = site.shared(Rc::new(Tidy), None).unwrap();
    site.run_on(Host::new(shared, HashSet::new(), Journaling::Off), &serde_json::json!({})).await.unwrap()
}

#[tokio::test]
async fn escapes_are_blocked() {
    let outcome = run("escape").await;
    let probes = outcome.result.expect("the escape flow runs to its end");
    let leaks: Vec<&String> = probes.as_object().unwrap().iter().filter(|(_, held)| **held != true).map(|(name, _)| name).collect();
    assert!(leaks.is_empty(), "the sandbox leaked: {leaks:?}");
}

#[tokio::test]
async fn an_endless_loop_times_out() {
    let failure = run("spin").await.result.unwrap_err();
    assert_eq!(failure.kind, "Timeout", "{}", failure.message);
}

#[tokio::test]
async fn a_memory_bomb_is_stopped() {
    let failure = run("hog").await.result.unwrap_err();
    assert!(failure.message.contains("memory"), "{} {}", failure.kind, failure.message);
}
