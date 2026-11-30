// Copyright Exograph, Inc. All rights reserved.
//
// Use of this software is governed by the Business Source License
// included in the LICENSE file at the root of this repository.
//
// As of the Change Date specified in that file, in accordance with
// the Business Source License, use of this software will be governed
// by the Apache License, Version 2.0.

//! Document limits through the GraphQL router, which the system router hands every POST to the
//! GraphQL path: a document far beyond the limits gets an ordinary GraphQL error answer, and the
//! next requests are answered normally.

use std::{any::Any, collections::HashMap, sync::Arc};

use async_graphql_parser::types::{
    FieldDefinition, OperationType, TypeDefinition, TypeKind, TypeSystemDefinition,
};

use async_trait::async_trait;
use common::{
    context::RequestContext,
    http::{MemoryRequestHead, MemoryRequestPayload, ResponsePayload},
    router::{PlainRequestPayload, Router},
};
use core_plugin_shared::{
    interception::{InterceptionMap, InterceptorIndex},
    profile::SchemaProfile,
    trusted_documents::TrustedDocuments,
};
use core_resolver::{
    InterceptedOperation, QueryResponse, QueryResponseBody,
    introspection::definition::schema::Schema,
    plugin::{SubsystemGraphQLResolver, SubsystemResolutionError},
    system_resolver::GraphQLSystemResolver,
    validation::field::ValidatedField,
};
use exo_env::{Environment, MapEnvironment};
use graphql_router::{GraphQLRouter, IntrospectionResolver};
use serde_json::{Value, json};

/// Smaller than a default thread stack, so work recursive in the nesting depth would fail here.
const STACK: usize = 1024 * 1024;

/// Stands in for the system router in the request context. Only internal queries (none here)
/// would reach it.
struct NoSystemRouter;

#[async_trait]
impl<'request> Router<PlainRequestPayload<'request>> for NoSystemRouter {
    async fn route(&self, _request: &PlainRequestPayload<'request>) -> Option<ResponsePayload> {
        None
    }
}

/// A subsystem with one query, `hello: String`, answering "world". Enough for the schema to have
/// a `Query` type and for a normal request to go all the way through resolution.
struct HelloResolver {
    types: Vec<TypeDefinition>,
}

impl HelloResolver {
    fn new() -> Self {
        let document = async_graphql_parser::parse_schema(
            "scalar String scalar Boolean type Query { hello: String }",
        )
        .expect("test schema does not parse");
        let types = document
            .definitions
            .into_iter()
            .filter_map(|definition| match definition {
                TypeSystemDefinition::Type(type_definition) => Some(type_definition.node),
                _ => None,
            })
            .collect();
        Self { types }
    }
}

#[async_trait]
impl SubsystemGraphQLResolver for HelloResolver {
    fn id(&self) -> &'static str {
        "hello"
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    async fn resolve<'a>(
        &'a self,
        operation: &'a ValidatedField,
        _operation_type: OperationType,
        _request_context: &'a RequestContext,
        _system_resolver: &'a GraphQLSystemResolver,
    ) -> Result<Option<QueryResponse>, SubsystemResolutionError> {
        Ok((operation.name.as_str() == "hello").then(|| QueryResponse {
            body: QueryResponseBody::Json(json!("world")),
            headers: vec![],
        }))
    }

    async fn invoke_interceptor<'a>(
        &'a self,
        _interceptor_index: InterceptorIndex,
        _intercepted_operation: &'a InterceptedOperation,
        _request_context: &'a RequestContext<'a>,
        _system_resolver: &'a GraphQLSystemResolver,
    ) -> Result<Option<QueryResponse>, SubsystemResolutionError> {
        Ok(None)
    }

    fn schema_queries(&self) -> Vec<FieldDefinition> {
        self.types
            .iter()
            .filter(|t| t.name.node.as_str() == "Query")
            .flat_map(|t| match &t.kind {
                TypeKind::Object(object) => object.fields.iter().map(|f| f.node.clone()).collect(),
                _ => vec![],
            })
            .collect()
    }

    fn schema_mutations(&self) -> Vec<FieldDefinition> {
        vec![]
    }

    fn schema_types(&self) -> Vec<TypeDefinition> {
        self.types
            .iter()
            .filter(|t| t.name.node.as_str() != "Query")
            .cloned()
            .collect()
    }
}

fn graphql_router(env: Arc<dyn Environment>) -> GraphQLRouter {
    let resolvers: Vec<Arc<dyn SubsystemGraphQLResolver + Send + Sync>> =
        vec![Arc::new(HelloResolver::new())];
    let schema = Arc::new(Schema::new_from_resolvers(
        &resolvers,
        &SchemaProfile::all(),
        Arc::new(None),
    ));
    GraphQLRouter::from_resolvers(
        resolvers,
        Some(Arc::new(IntrospectionResolver::new(schema.clone()))),
        schema,
        Arc::new(InterceptionMap::default()),
        Arc::new(InterceptionMap::default()),
        TrustedDocuments::all(),
        env,
    )
    .expect("failed to create the GraphQL router")
}

/// POST `{"query": query}` to /graphql; the status code and the JSON body.
async fn post(router: &GraphQLRouter, env: &dyn Environment, query: &str) -> (u16, Value) {
    let head = MemoryRequestHead::new(
        HashMap::from([(
            "content-type".to_string(),
            vec!["application/json".to_string()],
        )]),
        HashMap::new(),
        http::Method::POST,
        "/graphql".to_string(),
        Value::Null,
        None,
    );
    let payload = MemoryRequestPayload::new(json!({ "query": query }), head);
    let request_context = RequestContext::new(&payload, vec![], &NoSystemRouter, &None, env);
    let response = router.route(&request_context).await.expect("no response");
    let status = response.status_code.as_u16();
    let body = response.body.to_json().await.expect("response is not JSON");
    (status, body)
}

fn documents_beyond_the_limits() -> Vec<(&'static str, String)> {
    // Each shape at a base size far beyond the limits, and 50 times that.
    let mut documents = vec![];
    for multiplier in [1, 50] {
        let n = 2_000 * multiplier;
        documents.push((
            "list value",
            format!(
                "{{ __type(name: {}\"Query\"{}) {{ name }} }}",
                "[".repeat(n),
                "]".repeat(n)
            ),
        ));
        documents.push((
            "object value",
            format!(
                "{{ __type(name: {}\"Query\"{}) {{ name }} }}",
                "{a: ".repeat(n),
                "}".repeat(n)
            ),
        ));

        let n = 5_000 * multiplier;
        documents.push((
            "selection sets",
            format!(
                "{{ __schema {{ types {{ fields {{ type {} name {} }} }} }} }}",
                "{ ofType ".repeat(n),
                "}".repeat(n)
            ),
        ));
        documents.push((
            "inline fragments",
            format!(
                "{{ {} __typename {} }}",
                "... on Query { ".repeat(n),
                "}".repeat(n)
            ),
        ));

        let n = 1_500 * multiplier;
        let mut chain = String::from("{ ...F1 }\n");
        for i in 1..n {
            chain.push_str(&format!("fragment F{i} on Query {{ ...F{} }}\n", i + 1));
        }
        chain.push_str(&format!("fragment F{n} on Query {{ __typename }}\n"));
        documents.push(("fragment chain", chain));

        let n = 20_000 * multiplier;
        documents.push((
            "variable type",
            format!(
                "query($v: {}String{}) {{ __typename }}",
                "[".repeat(n),
                "]".repeat(n)
            ),
        ));
    }
    documents
}

#[test]
fn documents_beyond_the_limits_are_refused_and_the_next_request_works() {
    std::thread::Builder::new()
        .name("document-limits-router-test".into())
        .stack_size(STACK)
        .spawn(|| {
            tokio::runtime::Builder::new_current_thread()
                .build()
                .unwrap()
                .block_on(async {
                    let env: Arc<dyn Environment> = Arc::new(MapEnvironment::default());
                    let router = graphql_router(env.clone());

                    for (shape, document) in documents_beyond_the_limits() {
                        let (status, body) = post(&router, env.as_ref(), &document).await;
                        assert_eq!(status, 200, "{shape}: {body}");
                        let errors = body["errors"].as_array().expect("no errors array");
                        assert_eq!(errors.len(), 1, "{shape}: {body}");
                        let message = errors[0]["message"].as_str().unwrap();
                        let expected = if shape == "fragment chain" {
                            "Fragment spreads nest deeper than the maximum allowed depth 32"
                        } else {
                            "Document nesting exceeds the maximum allowed depth 64"
                        };
                        assert_eq!(message, expected, "{shape}");
                        assert!(errors[0]["locations"].is_array(), "{shape}: {body}");
                        assert!(body.get("data").is_none(), "{shape}: {body}");
                        // The answer names the limit; it does not send the document back.
                        assert!(body.to_string().len() < 300, "{shape}: answer too long");

                        // The next requests are answered normally.
                        let (status, body) = post(&router, env.as_ref(), "{ hello }").await;
                        assert_eq!(status, 200, "after {shape}: {body}");
                        assert_eq!(body, json!({"data": {"hello": "world"}}), "after {shape}");

                        let (status, body) = post(&router, env.as_ref(), INTROSPECTION_QUERY).await;
                        assert_eq!(status, 200, "after {shape}: {body}");
                        assert!(body.get("errors").is_none(), "after {shape}: {body}");
                        assert_eq!(
                            body["data"]["__schema"]["queryType"]["name"], "Query",
                            "after {shape}: {body}"
                        );
                    }
                });
        })
        .unwrap()
        .join()
        .expect("router test thread panicked");
}

/// The standard introspection query (graphql-js `getIntrospectionQuery`).
const INTROSPECTION_QUERY: &str = r#"
    query IntrospectionQuery {
      __schema {
        description
        queryType { name kind }
        mutationType { name kind }
        subscriptionType { name kind }
        types { ...FullType }
        directives { name description locations args { ...InputValue } }
      }
    }

    fragment FullType on __Type {
      kind
      name
      description
      fields(includeDeprecated: true) {
        name
        description
        args { ...InputValue }
        type { ...TypeRef }
        isDeprecated
        deprecationReason
      }
      inputFields { ...InputValue }
      interfaces { ...TypeRef }
      enumValues(includeDeprecated: true) { name description isDeprecated deprecationReason }
      possibleTypes { ...TypeRef }
    }

    fragment InputValue on __InputValue {
      name
      description
      type { ...TypeRef }
      defaultValue
    }

    fragment TypeRef on __Type {
      kind name ofType { kind name ofType { kind name ofType { kind name ofType {
      kind name ofType { kind name ofType { kind name ofType { kind name ofType {
      kind name ofType { kind name } } } } } } } } }
    }
"#;
