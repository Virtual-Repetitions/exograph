// Copyright Exograph, Inc. All rights reserved.
//
// Use of this software is governed by the Business Source License
// included in the LICENSE file at the root of this repository.
//
// As of the Change Date specified in that file, in accordance with
// the Business Source License, use of this software will be governed
// by the Apache License, Version 2.0.

use std::sync::Arc;

use core_plugin_shared::interception::InterceptionMap;
use core_plugin_shared::trusted_documents::TrustedDocuments;
use core_router::SystemLoadingError;

use core_resolver::plugin::SubsystemGraphQLResolver;
use core_resolver::{
    introspection::definition::schema::Schema, system_resolver::GraphQLSystemResolver,
    validation::document_limits::DocumentLimits,
};
use exo_env::Environment;

pub struct SystemLoader;

const EXO_MAX_SELECTION_DEPTH: &str = "EXO_MAX_SELECTION_DEPTH";
const EXO_MAX_DOCUMENT_DEPTH: &str = "EXO_MAX_DOCUMENT_DEPTH";
const EXO_MAX_FRAGMENT_DEPTH: &str = "EXO_MAX_FRAGMENT_DEPTH";
const EXO_MAX_FRAGMENT_SPREADS: &str = "EXO_MAX_FRAGMENT_SPREADS";

impl SystemLoader {
    pub fn create_system_resolver(
        mut subsystem_resolvers: Vec<Arc<dyn SubsystemGraphQLResolver + Send + Sync>>,
        introspection_resolver: Option<Arc<dyn SubsystemGraphQLResolver + Send + Sync>>,
        query_interception_map: Arc<InterceptionMap>,
        mutation_interception_map: Arc<InterceptionMap>,
        trusted_documents: TrustedDocuments,
        env: Arc<dyn Environment>,
        schema: Arc<Schema>,
    ) -> Result<GraphQLSystemResolver, SystemLoadingError> {
        if let Some(introspection_resolver) = introspection_resolver {
            subsystem_resolvers.push(introspection_resolver);
        }

        let (normal_query_depth_limit, introspection_query_depth_limit) =
            query_depth_limits(env.as_ref())?;
        let document_limits = document_limits(env.as_ref())?;

        Ok(GraphQLSystemResolver::new(
            subsystem_resolvers,
            query_interception_map,
            mutation_interception_map,
            trusted_documents,
            schema,
            env,
            normal_query_depth_limit,
            introspection_query_depth_limit,
            document_limits,
        ))
    }
}

/// Returns the maximum depth of a selection set for normal queries and introspection queries. We
/// hard-code the introspection query depth to 15 to accommodate the query invoked by GraphQL
/// Playground
pub fn query_depth_limits(env: &dyn Environment) -> Result<(usize, usize), SystemLoadingError> {
    const DEFAULT_QUERY_DEPTH: usize = 5;
    const DEFAULT_INTROSPECTION_QUERY_DEPTH: usize = 15;

    let query_depth = match env.get(EXO_MAX_SELECTION_DEPTH) {
        Some(e) => match e.parse::<usize>() {
            Ok(v) => Ok(v),
            Err(_) => Err(SystemLoadingError::Config(format!(
                "{EXO_MAX_SELECTION_DEPTH} env var must be set to a positive integer"
            ))),
        },
        None => Ok(DEFAULT_QUERY_DEPTH),
    }?;

    Ok((query_depth, DEFAULT_INTROSPECTION_QUERY_DEPTH))
}

/// Limits on document nesting and fragment use, each settable by an environment variable.
///
/// The parser and validator recurse per level of nesting and per fragment spread; these limits
/// bound that work. See `core_resolver::validation::document_limits` for what each one bounds.
pub fn document_limits(env: &dyn Environment) -> Result<DocumentLimits, SystemLoadingError> {
    let defaults = DocumentLimits::default();

    Ok(DocumentLimits {
        max_nesting_depth: positive_limit(env, EXO_MAX_DOCUMENT_DEPTH, defaults.max_nesting_depth)?,
        max_fragment_depth: positive_limit(
            env,
            EXO_MAX_FRAGMENT_DEPTH,
            defaults.max_fragment_depth,
        )?,
        max_fragment_spreads: positive_limit(
            env,
            EXO_MAX_FRAGMENT_SPREADS,
            defaults.max_fragment_spreads,
        )?,
    })
}

fn positive_limit(
    env: &dyn Environment,
    name: &str,
    default: usize,
) -> Result<usize, SystemLoadingError> {
    match env.get(name) {
        Some(value) => match value.parse::<usize>() {
            Ok(v) if v > 0 => Ok(v),
            _ => Err(SystemLoadingError::Config(format!(
                "{name} env var must be set to a positive integer"
            ))),
        },
        None => Ok(default),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use exo_env::MapEnvironment;

    #[test]
    fn document_limits_default_when_unset() {
        let env = MapEnvironment::default();
        assert_eq!(document_limits(&env).unwrap(), DocumentLimits::default());
    }

    #[test]
    fn document_limits_read_from_env() {
        let env = MapEnvironment::from([
            (EXO_MAX_DOCUMENT_DEPTH, "100"),
            (EXO_MAX_FRAGMENT_DEPTH, "10"),
            (EXO_MAX_FRAGMENT_SPREADS, "50"),
        ]);
        assert_eq!(
            document_limits(&env).unwrap(),
            DocumentLimits {
                max_nesting_depth: 100,
                max_fragment_depth: 10,
                max_fragment_spreads: 50,
            }
        );
    }

    #[test]
    fn document_limits_refuse_zero_and_garbage() {
        for name in [
            EXO_MAX_DOCUMENT_DEPTH,
            EXO_MAX_FRAGMENT_DEPTH,
            EXO_MAX_FRAGMENT_SPREADS,
        ] {
            for bad in ["0", "-1", "lots", ""] {
                let env = MapEnvironment::from([(name, bad)]);
                assert!(
                    document_limits(&env).is_err(),
                    "{name}={bad:?} should be refused"
                );
            }
        }
    }
}
