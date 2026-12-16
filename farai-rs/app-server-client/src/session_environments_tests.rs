use farai_platform_client::client::EnvironmentInfo;

use super::select_paired_environments;

fn environment(id: &str, name: &str, kind: &str, status: &str) -> EnvironmentInfo {
    EnvironmentInfo {
        id: id.to_string(),
        name: name.to_string(),
        kind: kind.to_string(),
        status: status.to_string(),
        runner_id: None,
    }
}

#[test]
fn default_selects_paired_runners_before_connectors() {
    let available = vec![
        environment("c1", "laptop", "connector", "paired"),
        environment("r1", "runner-0", "runner", "paired"),
        environment("c2", "office", "connector", "paired"),
        environment("r2", "runner-1", "runner", "paired"),
    ];
    let selected = select_paired_environments(&available, &[]).expect("paired selection");
    let ids: Vec<_> = selected
        .iter()
        .map(|environment| environment.id.as_str())
        .collect();
    assert_eq!(ids, ["r1", "r2", "c1", "c2"]);
}

#[test]
fn default_skips_unpaired_environments() {
    let available = vec![
        environment("c1", "laptop", "connector", "registered"),
        environment("r1", "runner-0", "runner", "paired"),
        environment("c2", "office", "connector", "disconnected"),
    ];
    let selected = select_paired_environments(&available, &[]).expect("paired selection");
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0].id, "r1");
}

#[test]
fn empty_selection_when_nothing_is_paired() {
    let available = vec![environment("c1", "laptop", "connector", "registered")];
    let selected = select_paired_environments(&available, &[]).expect("paired selection");
    assert!(selected.is_empty());
}

#[test]
fn requested_names_and_ids_select_in_order() {
    let available = vec![
        environment("c1", "laptop", "connector", "paired"),
        environment("r1", "runner-0", "runner", "paired"),
    ];
    let requested = vec!["laptop".to_string(), "r1".to_string()];
    let selected = select_paired_environments(&available, &requested).expect("named selection");
    let ids: Vec<_> = selected
        .iter()
        .map(|environment| environment.id.as_str())
        .collect();
    assert_eq!(ids, ["c1", "r1"]);
}

#[test]
fn requested_duplicates_are_deduplicated() {
    let available = vec![environment("c1", "laptop", "connector", "paired")];
    let requested = vec!["laptop".to_string(), "c1".to_string()];
    let selected = select_paired_environments(&available, &requested).expect("named selection");
    assert_eq!(selected.len(), 1);
}

#[test]
fn unknown_environment_errors_listing_available_names() {
    let available = vec![
        environment("c1", "laptop", "connector", "paired"),
        environment("r1", "runner-0", "runner", "paired"),
        environment("c2", "offline", "connector", "disconnected"),
    ];
    let requested = vec!["offline".to_string()];
    let error = select_paired_environments(&available, &requested)
        .expect_err("unpaired names are not selectable");
    assert!(error.contains("unknown environment `offline`"), "{error}");
    assert!(error.contains("laptop (connector)"), "{error}");
    assert!(error.contains("runner-0 (runner)"), "{error}");
    assert!(!error.contains("c2"), "{error}");
}

#[test]
fn unknown_environment_with_none_available() {
    let requested = vec!["anything".to_string()];
    let error = select_paired_environments(&[], &requested).expect_err("nothing selectable");
    assert!(
        error.contains("available paired environments: none"),
        "{error}"
    );
}
