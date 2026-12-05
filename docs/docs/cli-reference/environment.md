---
sidebar_position: 2
---

# Environment

Both [development](development/overview.md) and [production](production/exo-server.md) CLI support a few environment variables.

## HTTP Paths

- `EXO_SERVER_HOST`: The host address of the server. Defaults to `localhost` in development and `0.0.0.0` in production.
- `EXO_SERVER_PORT`: The port of the server. Defaults to `9876`.
- `EXO_SERVER_KEEP_ALIVE_SECS`: How many seconds an idle connection stays open for reuse. Defaults to `75`. Set it above the idle timeout of any proxy in front of the server, so the proxy never reuses a connection the server is closing. `0` disables keep-alive.
- `EXO_PLAYGROUND_HTTP_PATH`: The path to serve the GraphQL playground. Defaults to `/playground`.
- `EXO_GRAPHQL_HTTP_PATH`: The path to serve the GraphQL endpoint. Defaults to `/graphql`.
- `EXO_CORS_DOMAINS`: A comma-separated list of domains to allow CORS requests from. Defaults to `*` in development and empty in production.

## Authentication

JWT authentication may be specified by configuring one of the following environment variables (but not both):

- `EXO_JWT_SECRET`: The secret to use for signing JWT tokens. Defaults to a generated in "yolo" mode.
- `EXO_OIDC_URL`: The URL of the OIDC provider. For example, `https://<your-clerk-host>.clerk.accounts.dev`, `https://<your-auth0-host>.auth0.com` etc.

## Control

- `EXO_INTROSPECTION`: Whether to enable introspection. Defaults to `true` in development and `false` in production.
- `EXO_MAX_SELECTION_DEPTH`: The maximum allowed selection depth of a GraphQL query. Defaults to `15`.
- `EXO_MAX_DOCUMENT_DEPTH`: The deepest bracket nesting (`{`, `[` and `(` counted together, outside strings and comments) accepted in a GraphQL document. Checked before parsing. Defaults to `64`.
- `EXO_MAX_FRAGMENT_DEPTH`: The most fragment spreads allowed along any path of a GraphQL document (a fragment that spreads a fragment that spreads another, and so on). Defaults to `32`.
- `EXO_MAX_FRAGMENT_SPREADS`: The most fragment spreads expanded while validating one operation. Defaults to `1000`.

The parser and validator recurse once per level of nesting and per fragment spread; these three limits bound that work. A document over a limit gets an ordinary GraphQL validation error that names the limit. Raise a limit only as far as your clients need.

## Logging

- `EXO_LOG`: The log level. Defaults to `info`. See [Telemetry](/production/telemetry.md) for more information.

Besides these standard environment variables, each plugin supports configuration through additional environment variables. Please refer to each plugin's documentation for more information. Specifically for Postgres, see [its documentation](/postgres/configuration.md).
