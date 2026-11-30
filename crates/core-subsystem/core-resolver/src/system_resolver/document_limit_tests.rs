// Copyright Exograph, Inc. All rights reserved.
//
// Use of this software is governed by the Business Source License
// included in the LICENSE file at the root of this repository.
//
// As of the Change Date specified in that file, in accordance with
// the Business Source License, use of this software will be governed
// by the Apache License, Version 2.0.

//! Tests for the document limits (nesting depth, fragment depth, fragment spreads).
//!
//! Each document goes through `GraphQLSystemResolver::validate_operation`, the parse and validate
//! step every GraphQL request takes. Documents far beyond the limits run on a thread with a
//! reduced stack, so a change that made the work recursive in the nesting depth would fail these
//! tests rather than pass by chance. Documents at the limits run on a default-sized stack.

use std::{
    sync::{Arc, mpsc},
    time::Duration,
};

use core_plugin_shared::{interception::InterceptionMap, trusted_documents::TrustedDocuments};
use exo_env::MapEnvironment;

use super::GraphQLSystemResolver;
use crate::validation::{
    document_limits::{
        DEFAULT_MAX_FRAGMENT_DEPTH, DEFAULT_MAX_FRAGMENT_SPREADS, DEFAULT_MAX_NESTING_DEPTH,
        DocumentLimits,
    },
    document_validator::tests::create_test_schema,
    operation::ValidatedOperation,
    validation_error::ValidationError,
};

/// Smaller than a default thread stack.
const REDUCED_STACK: usize = 512 * 1024;
/// Rust's default stack size for spawned threads.
const DEFAULT_STACK: usize = 2 * 1024 * 1024;

const MULTIPLIERS: [usize; 3] = [1, 2, 50];

async fn resolver(selection_depth_limit: usize) -> GraphQLSystemResolver {
    GraphQLSystemResolver::new(
        vec![],
        Arc::new(InterceptionMap::default()),
        Arc::new(InterceptionMap::default()),
        TrustedDocuments::all(),
        Arc::new(create_test_schema().await),
        Arc::new(MapEnvironment::default()),
        selection_depth_limit,
        15,
        DocumentLimits::default(),
    )
}

/// Validate `query` on a fresh thread with `stack` bytes of stack, giving up after a minute.
fn validate_on_stack(
    resolver: &GraphQLSystemResolver,
    query: &str,
    stack: usize,
) -> Result<ValidatedOperation, ValidationError> {
    std::thread::scope(|scope| {
        let (sender, receiver) = mpsc::channel();
        std::thread::Builder::new()
            .name("deep-nesting-test".into())
            .stack_size(stack)
            .spawn_scoped(scope, move || {
                let _ = sender.send(resolver.validate_operation(query, None, None));
            })
            .expect("failed to spawn the test thread");
        receiver
            .recv_timeout(Duration::from_secs(60))
            .unwrap_or_else(|_| {
                // Validation is stuck. Fail without waiting for the thread to finish.
                eprintln!("validation did not finish within a minute");
                std::process::exit(101)
            })
    })
}

fn list_value(n: usize) -> String {
    format!(
        "{{ concert(id: {}1{}) {{ id }} }}",
        "[".repeat(n),
        "]".repeat(n)
    )
}

fn object_value(n: usize) -> String {
    format!(
        "{{ concert(id: {}1{}) {{ id }} }}",
        "{a: ".repeat(n),
        "}".repeat(n)
    )
}

/// `concert { venue { concerts { venue ...` — valid against the schema at every level.
fn selection_sets(n: usize) -> String {
    let mut query = String::from("{ concert(id: 1) ");
    for level in 0..n {
        query.push_str(if level % 2 == 0 {
            "{ venue "
        } else {
            "{ concerts "
        });
    }
    query.push_str("{ id }");
    query.push_str(&" }".repeat(n));
    query.push_str(" }");
    query
}

fn inline_fragments(n: usize) -> String {
    format!(
        "{{ {} __typename {} }}",
        "... on Query { ".repeat(n),
        "}".repeat(n)
    )
}

/// `n` spreads deep: the operation spreads F1, each Fi spreads F(i+1), Fn selects a field.
fn fragment_chain(n: usize) -> String {
    let mut query = String::from("{ ...F1 }\n");
    for i in 1..n {
        query.push_str(&format!("fragment F{i} on Query {{ ...F{} }}\n", i + 1));
    }
    query.push_str(&format!("fragment F{n} on Query {{ __typename }}\n"));
    query
}

fn variable_type(n: usize) -> String {
    format!(
        "query($v: {}Int{}) {{ concert(id: 1) {{ id }} }}",
        "[".repeat(n),
        "]".repeat(n)
    )
}

/// `shape` at `base_size` levels and at 2x and 50x that, all far beyond the nesting limit.
async fn assert_refused_as_too_deep(shape: fn(usize) -> String, base_size: usize) {
    let resolver = resolver(5).await;
    for multiplier in MULTIPLIERS {
        let query = shape(base_size * multiplier);
        match validate_on_stack(&resolver, &query, REDUCED_STACK) {
            Err(ValidationError::DocumentTooDeep { max_depth, .. }) => {
                assert_eq!(max_depth, DEFAULT_MAX_NESTING_DEPTH)
            }
            other => panic!("{multiplier}x: expected DocumentTooDeep, got {other:?}"),
        }
    }
}

#[tokio::test]
async fn list_values_beyond_the_limit_are_refused() {
    assert_refused_as_too_deep(list_value, 2_000).await;
}

#[tokio::test]
async fn object_values_beyond_the_limit_are_refused() {
    assert_refused_as_too_deep(object_value, 2_000).await;
}

#[tokio::test]
async fn selection_sets_beyond_the_limit_are_refused() {
    assert_refused_as_too_deep(selection_sets, 5_000).await;
}

#[tokio::test]
async fn inline_fragments_beyond_the_limit_are_refused() {
    assert_refused_as_too_deep(inline_fragments, 5_000).await;
}

#[tokio::test]
async fn variable_types_beyond_the_limit_are_refused() {
    assert_refused_as_too_deep(variable_type, 20_000).await;
}

#[tokio::test]
async fn fragment_chains_beyond_the_limit_are_refused() {
    let resolver = resolver(5).await;
    for multiplier in MULTIPLIERS {
        let query = fragment_chain(1_500 * multiplier);
        match validate_on_stack(&resolver, &query, REDUCED_STACK) {
            Err(ValidationError::FragmentSpreadsTooDeep { max_depth, .. }) => {
                assert_eq!(max_depth, DEFAULT_MAX_FRAGMENT_DEPTH)
            }
            other => panic!("{multiplier}x: expected FragmentSpreadsTooDeep, got {other:?}"),
        }
    }
}

/// Thirty fragments that each spread the next one twice: refused by the spread limit before
/// they are all expanded.
#[tokio::test]
async fn fragment_fan_out_beyond_the_spread_limit_is_refused() {
    let resolver = resolver(5).await;
    let n = 30;
    let mut query = String::from("{ ...F1 }\n");
    for i in 1..n {
        query.push_str(&format!(
            "fragment F{i} on Query {{ ...F{next} ...F{next} }}\n",
            next = i + 1
        ));
    }
    query.push_str(&format!("fragment F{n} on Query {{ __typename }}\n"));

    match validate_on_stack(&resolver, &query, REDUCED_STACK) {
        Err(ValidationError::TooManyFragmentSpreads { max_spreads, .. }) => {
            assert_eq!(max_spreads, DEFAULT_MAX_FRAGMENT_SPREADS)
        }
        other => panic!("expected TooManyFragmentSpreads, got {other:?}"),
    }
}

/// A nesting shape: its name, the function that builds it `n` levels deep, and how many brackets
/// it adds around those `n` levels.
type NestingShape = (&'static str, fn(usize) -> String, usize);

/// Every shape exactly at the nesting limit gets past the depth check and through the parser and
/// validator on a default-sized stack; one more level is refused.
#[tokio::test]
async fn documents_at_the_nesting_limit_are_parsed_and_validated() {
    // A selection depth limit high enough that the selection-set shape is validated all the way.
    let resolver = resolver(100).await;
    let limit = DEFAULT_MAX_NESTING_DEPTH;

    let shapes: [NestingShape; 5] = [
        ("list value", list_value, 2),
        ("object value", object_value, 2),
        ("selection sets", selection_sets, 2),
        ("inline fragments", inline_fragments, 1),
        ("variable type", variable_type, 1),
    ];

    for (name, shape, extra) in shapes {
        let at_limit = shape(limit - extra);
        let result = validate_on_stack(&resolver, &at_limit, DEFAULT_STACK);
        assert!(
            !matches!(result, Err(ValidationError::DocumentTooDeep { .. })),
            "{name} at the limit was refused as too deep"
        );
        match name {
            "selection sets" | "variable type" => {
                assert!(result.is_ok(), "{name} at the limit: {result:?}")
            }
            "inline fragments" => assert!(matches!(
                result,
                Err(ValidationError::InlineFragmentNotSupported(_))
            )),
            _ => assert!(
                matches!(result, Err(ValidationError::InvalidArgumentType { .. })),
                "{name} at the limit: {result:?}"
            ),
        }

        let over_limit = shape(limit - extra + 1);
        assert!(
            matches!(
                validate_on_stack(&resolver, &over_limit, DEFAULT_STACK),
                Err(ValidationError::DocumentTooDeep { .. })
            ),
            "{name} one level over the limit was not refused"
        );
    }
}

/// A `where` filter nested as deep as the limit allows (30 levels of `and`) is valid.
#[tokio::test]
async fn deep_filter_at_the_limit_validates() {
    let resolver = resolver(5).await;
    let filter = |levels: usize| {
        format!(
            "{{ concerts(where: {}{{id: {{eq: 1}}}}{}) {{ id }} }}",
            "{and: [".repeat(levels),
            "]}".repeat(levels)
        )
    };
    // 2 brackets for `{ concerts(`, 2 per `and` level, 2 for the innermost filter.
    let levels = (DEFAULT_MAX_NESTING_DEPTH - 4) / 2;
    let result = validate_on_stack(&resolver, &filter(levels), DEFAULT_STACK);
    assert!(result.is_ok(), "{result:?}");

    assert!(matches!(
        validate_on_stack(&resolver, &filter(levels + 1), DEFAULT_STACK),
        Err(ValidationError::DocumentTooDeep { .. })
    ));
}

#[tokio::test]
async fn fragment_limits_allow_up_to_the_limit() {
    let resolver = resolver(5).await;

    let result = validate_on_stack(
        &resolver,
        &fragment_chain(DEFAULT_MAX_FRAGMENT_DEPTH),
        DEFAULT_STACK,
    );
    assert!(result.is_ok(), "{result:?}");
    assert!(matches!(
        validate_on_stack(
            &resolver,
            &fragment_chain(DEFAULT_MAX_FRAGMENT_DEPTH + 1),
            DEFAULT_STACK
        ),
        Err(ValidationError::FragmentSpreadsTooDeep { .. })
    ));

    let spreads = |count: usize| {
        format!(
            "{{ {} }}\nfragment F on Query {{ __typename }}",
            "...F ".repeat(count)
        )
    };
    let result = validate_on_stack(
        &resolver,
        &spreads(DEFAULT_MAX_FRAGMENT_SPREADS),
        DEFAULT_STACK,
    );
    assert!(result.is_ok(), "{result:?}");
    assert!(matches!(
        validate_on_stack(
            &resolver,
            &spreads(DEFAULT_MAX_FRAGMENT_SPREADS + 1),
            DEFAULT_STACK
        ),
        Err(ValidationError::TooManyFragmentSpreads { .. })
    ));
}

/// The standard introspection query (graphql-js `getIntrospectionQuery`, used by the playground
/// and by codegen tools) passes with the default limits.
#[tokio::test]
async fn standard_introspection_query_validates() {
    let resolver = resolver(5).await;
    let result = validate_on_stack(&resolver, INTROSPECTION_QUERY, DEFAULT_STACK);
    assert!(result.is_ok(), "{result:?}");
}

/// Brackets in strings, block strings and comments do not count toward the limit.
#[tokio::test]
async fn brackets_in_strings_and_comments_do_not_count() {
    let resolver = resolver(5).await;
    let noise = "[".repeat(10_000);
    let query = format!(
        "{{\n  # {noise}\n  concerts(where: {{title: {{eq: \"{noise}\"}}}}) {{ id }}\n  \
         venues(where: {{name: {{eq: \"\"\"{noise}\n{noise}\"\"\"}}}}) {{ id }}\n}}"
    );
    let result = validate_on_stack(&resolver, &query, REDUCED_STACK);
    assert!(result.is_ok(), "{result:?}");
}

const INTROSPECTION_QUERY: &str = r#"
    query IntrospectionQuery {
      __schema {
        description
        queryType { name kind }
        mutationType { name kind }
        subscriptionType { name kind }
        types {
          ...FullType
        }
        directives {
          name
          description
          locations
          args {
            ...InputValue
          }
        }
      }
    }

    fragment FullType on __Type {
      kind
      name
      description
      fields(includeDeprecated: true) {
        name
        description
        args {
          ...InputValue
        }
        type {
          ...TypeRef
        }
        isDeprecated
        deprecationReason
      }
      inputFields {
        ...InputValue
      }
      interfaces {
        ...TypeRef
      }
      enumValues(includeDeprecated: true) {
        name
        description
        isDeprecated
        deprecationReason
      }
      possibleTypes {
        ...TypeRef
      }
    }

    fragment InputValue on __InputValue {
      name
      description
      type { ...TypeRef }
      defaultValue
    }

    fragment TypeRef on __Type {
      kind
      name
      ofType {
        kind
        name
        ofType {
          kind
          name
          ofType {
            kind
            name
            ofType {
              kind
              name
              ofType {
                kind
                name
                ofType {
                  kind
                  name
                  ofType {
                    kind
                    name
                    ofType {
                      kind
                      name
                      ofType {
                        kind
                        name
                      }
                    }
                  }
                }
              }
            }
          }
        }
      }
    }
"#;
