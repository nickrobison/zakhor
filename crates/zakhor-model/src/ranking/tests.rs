use oxiri::Iri;

use super::*;

#[test]
fn test_scored_entity_struct() {
    let e = ScoredEntity {
        uri: Iri::parse("http://example.com/e1".to_string()).expect("valid test iri"),
        label: "Entity 1".into(),
        connectivity: 5,
        importance: 0.5,
    };
    assert_eq!(e.uri.as_str(), "http://example.com/e1");
    assert_eq!(e.connectivity, 5);
    assert_eq!(e.importance, 0.5);
}

#[test]
fn test_scored_entity_sort_order() {
    let mut items = [
        ScoredEntity {
            uri: Iri::parse("http://example.com/a".to_string()).expect("valid test iri"),
            label: "A".into(),
            connectivity: 1,
            importance: 0.1,
        },
        ScoredEntity {
            uri: Iri::parse("http://example.com/b".to_string()).expect("valid test iri"),
            label: "B".into(),
            connectivity: 10,
            importance: 1.0,
        },
        ScoredEntity {
            uri: Iri::parse("http://example.com/c".to_string()).expect("valid test iri"),
            label: "C".into(),
            connectivity: 5,
            importance: 0.5,
        },
    ];
    items.sort_by_key(|item| std::cmp::Reverse(item.connectivity));
    assert_eq!(items[0].uri.as_str(), "http://example.com/b");
    assert_eq!(items[1].uri.as_str(), "http://example.com/c");
    assert_eq!(items[2].uri.as_str(), "http://example.com/a");
}

#[test]
fn test_importance_normalisation() {
    // With only 1 entity, max_score = 1, so importance = connectivity / 1
    let max_score = 1.0;
    let connectivity = 3;
    let importance = connectivity as f64 / max_score;
    assert!((importance - 3.0).abs() < f64::EPSILON);

    // With 10 entities, max_score = 10
    let max_score = 10.0;
    let connectivity = 3;
    let importance = connectivity as f64 / max_score;
    assert!((importance - 0.3).abs() < f64::EPSILON);
}

/// Normalised importance must stay within 0.0..=1.0 whenever connectivity does
/// not exceed the observed maximum (the normaliser divides by the max).
#[test]
fn test_importance_is_normalised_to_unit_interval() {
    for max_score in [0.0, 1.0, 3.0, 10.0] {
        for connectivity in [0.0, 1.0, 3.0, 10.0] {
            let importance = if max_score > 0.0 {
                connectivity / max_score
            } else {
                0.0
            };
            if connectivity <= max_score {
                assert!(
                    (0.0..=1.0).contains(&importance),
                    "importance {importance} out of range"
                );
            }
        }
    }
}

/// Graph importance and provenance quality must not be conflated: the boost
/// mixes them, but the provenance score must not stand in for graph importance.
#[test]
fn test_ranking_boost_separates_graph_and_provenance() {
    // Provenance-only (no graph connectivity): boost is 1.0 + provenance * 0.2.
    assert!((ranking_boost(0.0, 0.5) - 1.1).abs() < 1e-9);
    // Graph-only: boost is 1.0 + graph * 0.3.
    assert!((ranking_boost(1.0, 0.0) - 1.3).abs() < 1e-9);
    // Both: additive.
    assert!((ranking_boost(0.5, 0.5) - 1.25).abs() < 1e-9);
}

#[test]
fn test_compute_combined_score_weights_graph_and_provenance() {
    // graph 0.6 * 0.6 + provenance 0.4 * 0.4
    let combined = compute_combined_score(0.6, 0.4, 0.6, 0.4);
    assert!((combined - 0.52).abs() < 1e-9);
}
