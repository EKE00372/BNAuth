use super::*;
use tests::{add_group, drain, start_memory};

#[test]
fn restore_retry_reuses_the_candidate_and_only_acknowledges_it_after_success() {
    let original = VaultSnapshot::new_empty();
    let (mut app, behavior) = start_memory(&original, RepositoryState::default());
    let mut candidate = add_group(&original, "Test group");
    app.commit(|| candidate.clone()).unwrap();
    assert_eq!(app.current.as_deref(), Some(&original));
    assert_eq!(drain(&mut app), [Event::Failed]);
    assert_eq!(app.current.as_deref(), Some(&original));
    assert!(app.has_pending());
    assert!(app.repository_state.allows_growth());
    {
        let mut repo = behavior.lock().unwrap();
        repo.fail_commit = None;
        // The installed backup crosses 31 MiB.
        repo.limit_after_save = true;
    }
    app.retry().unwrap();
    assert_eq!(drain(&mut app), [Event::Committed]);
    assert!(app.warning.is_none() && !app.has_pending());
    assert!(app.repository_state.allows_writes());
    assert!(!app.repository_state.allows_growth());
    let attempts = [candidate.clone(), candidate.clone()];
    candidate.revision += 1;
    assert_eq!(app.current.as_deref(), Some(&candidate));
    assert!(app.retry().is_err());
    assert_eq!(behavior.lock().unwrap().commits, attempts);
}
