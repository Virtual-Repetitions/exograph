# Fork backlog

Fork-side improvements we want in Exograph itself, found while building on it in
`vreps-exo` / `jrnba_app`. GitHub Issues are disabled on this fork, so this file
is the backlog.

> **Do not file any of these upstream.** Nothing in this repo gets sent to the
> public `exograph/exograph` — no issues, comments, or PRs. See
> [CLAUDE.md](CLAUDE.md).

Each entry records what we hit, why it matters, and what we currently do about
it, so the workaround can be removed when the fix lands.

---

## 1. `update` mutations fail closed when the access predicate requires a join

**Status:** open — worked around in `vreps-exo`
**Found:** 2026-08-25, chasing a coach-facing "Not authorized" in jrnba_app#253

An `update` access predicate that can only be proven through a relation
traversal is not enforced — it is rejected outright. The mutation returns
`Not authorized` to every non-privileged caller **even when the predicate is
unambiguously true** for the target row.

`query` and `delete` with the identical predicate shape work correctly. It is
`update` specifically.

```
@access(
  update = (AuthContext.role == "admin" || self.tag.owner_uuid == AuthContext.userId)
)
type PublicTraining {
  @pk uuid: Uuid
  tag_uuid: Uuid
  @manyToOne @column("tag_uuid") tag: Tag?
  show_filter_tags: Boolean
}
```

Measured against a caller who owns the tag, so the predicate holds:

| Operation | Predicate    | Result                             |
| --------- | ------------ | ---------------------------------- |
| `query`   | `self.tag.*` | works                              |
| `delete`  | `self.tag.*` | works                              |
| `update`  | `self.tag.*` | **Not authorized**, even when true |

Confirmed in SQL that the predicate evaluates true for the row, and that the
same rule anchored on a **column of the mutated table**
(`self.owner_uuid == AuthContext.userId`) behaves correctly — unauthorized rows
are filtered and the mutation returns null rather than erroring.

**Why it matters.** Any entity whose write authority is defined in terms of a
parent row is silently **admin-only for updates**. The rule reads as though it
grants access to owners and the schema gives no hint otherwise; it surfaces only
at runtime, as a blanket `Not authorized` that is indistinguishable from an
ordinary denial. It gets misdiagnosed as bad ownership data or a JWT problem.

**Wanted.** Either push the join into the UPDATE's residual predicate (Postgres
supports `UPDATE ... FROM`, and the working `delete` path already does the
equivalent) — or, if a predicate genuinely cannot be enforced for an operation,
**fail at compile time**. A rule that can never grant access should not compile
silently. The compile-time check alone would have saved the debugging.

**Workaround today.** `vreps-exo` bypasses the rule with a computed resolver
that re-implements the ownership check in SQL and writes with raw SQL:
`schema/computed/tags/set-public-training-filter-tags.ts`, and
`reorder-tag-contents.ts` before it. That moves authorization out of the
declarative layer and duplicates the ownership rules, where drift is a privilege
bug. Both resolvers can be deleted when this is fixed.

---

## 2. A top-level `or` in a `where` object silently drops sibling column filters

**Status:** open — worked around repo-wide in jrnba_app
**Found:** 2026-08-24, verified empirically against a local exo

If a `where` object contains a top-level `or` key, **all sibling column filters
in that object are silently ignored**. The filter collapses to just the
disjunction — not AND, not OR-with-siblings. Siblings are dropped.

```graphql
where: { owner_uuid: { eq: $me }, or: [...] }   # matches rows for ANY owner
```

**Why it matters.** It fails open and silently, on filters that look obviously
correct. In our case it produced a phantom "already has an active subscription"
warning, and a webhook supersede query that would have canceled **unrelated
customers' subscriptions** had it shipped. There is no error and no warning —
the query just returns more than it should.

**Wanted.** Reject the combination at compile time, or AND the siblings with the
disjunction. Either is fine; silently discarding a filter the user wrote is not.

**Workaround today.** Always compose explicitly:
`where: { and: [{ col: {...} }, { or: [...] }] }`. Fixed across 9 call sites in
jrnba_app#248.

---

## 3. `QueryExtractor` treats a null `@query` context field as an extraction error

**Status:** open — worked around in `vreps-exo` with a sentinel
**Found:** 2026-08-13 (vreps-exo#266)

A context field sourced from `@query(...)` that resolves to null is treated as a
context-extraction failure, and every extraction failure renders as
`Not authorized`. The result: any principal whose `userEmail` resolved to null —
service JWTs, and real users with a NULL `users.email` — got a blanket
`Not authorized` on **every** `requiresAuth` computed op, while ordinary CRUD
kept working.

Chain: computed op `@inject auth: AuthContext` → `userEmail` is
`@query("resolveAuthEmail")` → null result errors in
`crates/common/src/context/provider/query.rs` → rendered as `Not authorized` in
`context/error.rs`.

**Why it matters.** The failure is attributed to authorization when the cause is
an optional field being absent, so debugging starts at roles and claims and
never reaches the context pipeline. `resolveAuthRole` returning the correct role
does not clear it.

**Wanted.** `QueryExtractor` should return `Ok(None)` for a null result on an
**optional** context field rather than erroring. Separately, context-extraction
failures would ideally not be indistinguishable from access denials.

**Workaround today.** `resolveAuthEmail` returns an empty-string sentinel
instead of null, and the `UserInvite` invitee-email predicate excludes `""`.

---

## 4. `ExographError` is the only channel for client-visible resolver messages

**Status:** open — low priority, noted for completeness
**Found:** 2026-08-25, alongside item 1

Errors thrown from a Deno resolver reach the client only when they are
`ExographError`; everything else is masked as `Internal server error`. That is a
reasonable default, but the class is easy to lose — any wrapper that rebuilds an
error (to add context, say) downgrades a deliberate user-facing message into an
opaque one, with nothing at compile time or in logs to indicate it happened.

We hit exactly that in our own helper: a debug aid rebuilt matching errors as a
plain `Error` and so silently swallowed every auth message our resolvers raised
(fixed in vreps-exo#281).

**Wanted.** Some way to mark a message as client-visible that survives being
wrapped — an error `cause` chain that is walked when deciding visibility would
be enough.

---

## 5. Playground paper cuts — shipped in v0.31.0 (PR #60)

A pass over `playground/lib` found and fixed three root causes. Playground
assets are **embedded in the `exo` binary at compile time**
(`crates/playground-router/src/playground.rs` includes `playground/app/dist`),
so seeing changes requires `playground/lib` build → `playground/app` build →
`cargo build`.

**Fixed:**

- **Cmd+K doc search never worked.** The fork's
  `KEY_MAP.searchInDocs.key = "Ctrl-K"` line only changed the label in the
  shortcuts dialog; the real listener in `@graphiql/plugin-doc-explorer` is
  hardcoded to Cmd/Ctrl+**Alt**+K. Fixed with our own capture-phase Cmd+K /
  Ctrl+K listener in `GraphiQLPlayground.tsx`.
- **Saved-profile headers didn't apply until toggled.** Three stacked causes in
  `HeaderProfileSelector.tsx`: (1) GraphiQL renders one editor-tool section
  whose `aria-label` flips between "Variables" and "Headers"; the selector
  portal polled for `[aria-label="Headers"]`, so with the default Variables tab
  the whole profile machinery never mounted until the Headers tab was opened.
  (2) Generated JWTs are minted with a 10-minute expiry and were never
  refreshed. (3) A non-persisted `signedIn` flag blocked generated profiles
  after every reload. Fixed: apply-logic now always mounts (UI portals in/out
  via MutationObserver), tokens re-mint every 4 minutes and on window focus,
  sign-in gate removed.

**Still open / notes:**

- "Limited documentation in the UI": doc comments in `.exo` files DO flow
  through introspection (`doc_comments` is threaded through the postgres
  builders and introspection resolvers), and the doc explorer plugin is
  enabled. Most of the perceived gap was the unreachable doc search (fixed
  above) plus few doc comments written in our own schema. If docs still feel
  thin, next step is auditing which generated constructs (filter inputs,
  ordering args, etc.) lack descriptions server-side.
- Upstream GraphiQL's built-in search matches type/field names only (no
  descriptions); deeper search would be an upstream-shaped change.

---

## 6. Endpoint auth for the playground and MCP — shipped in v0.31.0 / v0.32.0

**Status:** both gates shipped (PR #61 in v0.31.0, PR #63 in v0.32.0), and
enabled on the staging deployment as of 2026-08-26.

The playground (and, while the gate is configured, introspection queries) can
be put behind GitHub OAuth via `EXO_PLAYGROUND_AUTH_GITHUB_CLIENT_ID` /
`_CLIENT_SECRET` / `_ORG` / `_USERS` / `_SESSION_SECRET`. The MCP endpoint can
be gated with `EXO_MCP_SECRET` (presented in `X-Exo-MCP-Secret`), and a valid
playground session is accepted in its place, so enabling the playground gate
also closes MCP. Rationale and setup in the PR descriptions.

Since v0.33.0, introspection has a shared-secret side door for headless
clients: `EXO_INTROSPECTION_SECRET`, presented in `X-Exo-Introspection-Secret`.
It mirrors the MCP gate (either the secret or a playground session is
accepted; setting the secret alone also gates introspection) and exists
because the session cookie can only be obtained by a human in a browser —
turning the gate on had locked out AutoGQL's schema download in playbook-git
with blanket `Not authorized` responses.

**Remaining open items:**

- Neither gate has been exercised against a real GitHub OAuth app; the MCP
  secret was verified end-to-end against a running server, the OAuth flow was
  not. Needs one staging pass.
- MCP still runs with `TrustedDocumentEnforcement::DoNotEnforce`, so if we ever
  lock `/graphql` to persisted queries, `/mcp` stays an arbitrary-query surface
  for authenticated callers.
- `create_mcp_router` still ignores `introspection_mode`. Left deliberately:
  MCP's purpose is to hand the schema to an LLM, and honoring
  `EXO_INTROSPECTION=false` there would break MCP in production. The auth gate
  is the intended fix instead.

<details>
<summary>Original finding (2026-08-26), kept for the record</summary>

The MCP endpoint (`EXO_ENABLE_MCP`, **on by default**, and live on our
Fly deployments since nothing sets it) was not covered by the playground gate,
or by any other:

- `McpRouter::route` performs **no authentication of any kind** — `suitable()`
  matches on path and HTTP method only. There is no shared-secret / API-key
  setting for MCP anywhere in the codebase.
- A single unauthenticated `tools/list` returns the **entire GraphQL schema**.
  `EXO_MCP_MODE` defaults to `combined`, which embeds the full introspection
  SDL in the `execute_query` tool's *description*, and `handle_tools_list`
  renders every tool's description. No tool call is required.
- **`EXO_INTROSPECTION=false` does not stop this.** `create_mcp_router`
  (`crates/system-router/src/system_router.rs`) constructs its own
  `IntrospectionResolver` unconditionally and never consults
  `introspection_mode`. The same separate-instance problem means PR #61's
  session guard does not reach it either.
- MCP also runs with `TrustedDocumentEnforcement::DoNotEnforce`, so if we ever
  lock `/graphql` to persisted queries, `/mcp` stays an arbitrary-query surface.

**Not** a data-exposure hole: `execute_query` resolves through the normal
GraphQL pipeline with the request's context, so `@access` rules apply and an
anonymous MCP caller gets exactly anonymous-role data — the same as an
anonymous POST to `/graphql`. The exposure is the schema plus an
unauthenticated arbitrary-query surface.

**What exists for auth today:** JWTs flow through identically to GraphQL (so
`@access` works), and `EXO_WWW_AUTHENTICATE_HEADER` adds a `WWW-Authenticate`
header on 401 as an OAuth discovery hint for MCP clients. Neither gates the
endpoint.

**Action at the time:** `EXO_ENABLE_MCP=false` on prod/staging — verified to
remove the router from the chain entirely (`system_router.rs:328`), not merely
hide the playground's MCP tab. Still a valid option; `EXO_MCP_SECRET` is now the
alternative for deployments that want MCP to stay reachable.

</details>

**Docs links, for reference:** internal-doc links in the playground need no
feature work. `//!` at the top of an `.exo` file becomes `__schema.description`
and renders as markdown (links included) on the doc explorer's landing page;
`///` doc comments on types/fields do the same per element. As of PR #60 those
links open in a new tab.

---

## 7. The playground gate closes `__typename`, breaking liveness probes

**Status:** fixed in v0.33.0 — the guard now passes root-level `__typename`
through to the inner resolver (the first suggested fix below). It returns a
literal, schema-independent string and discloses nothing the gate protects.
`jrnba_app`'s `/api/uptime` had already been worked around by changing the
probe query; `{ __typename }` probes work again once v0.33.0 is deployed.
**Found:** 2026-08-26, on the first staging deploy of v0.32.0

Enabling `EXO_PLAYGROUND_AUTH_GITHUB_CLIENT_ID` wraps the introspection resolver
in `PlaygroundSessionGuardedResolver`
(`crates/system-router/src/system_router.rs:154`), which rejects anything the
introspection subsystem serves. That subsystem serves **`__typename`** as well as
`__schema` and `__type` (`introspection-subsystem/introspection-resolver/src/root_resolver.rs:43`),
so a gated deployment answers `query { __typename }` with `Not authorized`.

Verified on staging:

```console
$ curl -s -X POST https://<host>/graphql -H 'content-type: application/json' \
    -d '{"query":"query UptimePing { __typename }"}'
{"errors": [{"message":"Not authorized"}]}
```

No credential fixes it. The guard checks for a playground **session cookie**, so
even a valid admin JWT is rejected — confirmed by re-running the above with one
attached. Only a browser that completed the GitHub OAuth flow can satisfy it.

**Why it matters.** `{ __typename }` is the conventional GraphQL liveness ping —
cheap, schema-independent, and what monitors reach for. `jrnba_app`'s
`/api/uptime` used exactly that, so turning the gate on converted a healthy
system into a paging one. It is also the kind of breakage that looks like an
outage rather than a config change, because the error says `Not authorized`
without naming the gate.

Nested `__typename` is unaffected — it resolves through the owning subsystem's
field resolver, not the introspection subsystem — so Apollo's automatic
`__typename` injection keeps working and ordinary app traffic is fine. Only a
root-level `__typename`-only query hits this.

**Suggested fix.** Exempt `__typename` from the guard. It returns the literal
schema-independent string `"Query"` and discloses nothing that gating
`__schema`/`__type` is meant to protect, so the guard could pass it through to
the inner resolver rather than rejecting. Alternatively, gate on the field name
inside `PlaygroundSessionGuardedResolver::resolve` instead of on the resolver as
a whole.

**Workaround in use.** `jrnba_app`'s uptime check now calls `healthCheckE2E`
(a real resolver, authenticated by a `secret` argument rather than a JWT, with
external dependencies switched off) instead of pinging `__typename`.

---

## 8. Every user-facing GraphQL error is reported to Sentry as an error

**Status:** classification implemented on `fix/sentry-classify-expected-errors`;
unshipped until an engine release picks it up
**Found:** 2026-08-28, auditing "new errors since the recent deploys" in vreps-exo

`capture_graphql_error` in `crates/graphql-router/src/graphql_router.rs` is called
for every `SystemResolutionError` and always reports at `Level::Error`:

```rust
Err(err @ SystemResolutionError::RequestError(e)) => {
    tracing::error!("Error while resolving request: {:?}", e);
    capture_graphql_error(err, request_context, StatusCode::BAD_REQUEST);
}
Err(err) => {
    capture_graphql_error(err, request_context, StatusCode::OK);
}
```

Nothing distinguishes an internal fault from an ordinary, expected outcome, so
access denials, validation errors from stale clients, and declared business-rule
results are all filed as production errors.

**Why it matters.** In `vreps-exo` the loudest issues in the tracker are almost
entirely the system working correctly:

| Sentry issue | Lifetime events | What it is |
| ------------ | --------------- | ---------- |
| `Not authorized` | 16,890 | access rules denying, as written |
| `Field 'country_code_lock' is not valid for type 'PublicPlaybook'` | 477 | a stale client selecting a dropped column |
| `Invalid or expired code` | 829 | a user mistyping an invite code |
| `Invite is not pending` | 89 | an already-accepted invite |
| `Gear already owned` | 76 | a store rule refusing a duplicate purchase |

Genuine faults — an `Internal server error` group running ~66 events/day — sit
underneath that and do not stand out. The noise also sets the baseline, so a real
regression does not visibly move the numbers. Every negative-control test ("does a
non-owner get denied?") files a fresh production-looking issue.

**Wanted.** Classify before capturing. Denials, validation failures against a
published schema, and declared `ExographError` business results are expected: log
and count them, but do not file them as Sentry errors. Reserve error-level capture
for the variants that represent a fault the server did not intend.

Failing a full classification, an env flag to select which classes are captured
would let each environment narrow it. Note `SENTRY_CAPTURE_ERROR_RESULTS` already
exists in `vreps-exo` for the *Deno* resolver path and does **not** control this
engine path despite the shared name — worth reconciling.

**Done.** `is_expected_user_error` in `crates/graphql-router/src/graphql_router.rs`
classifies before capturing. Expected: `Validation`, `RequestError`,
`TrustedDocumentResolution`, and the `Authorization`, `InvalidField` and
`UserDisplayError` subsystem variants. Still captured: everything else, including
`ContextExtraction` (a null `@query` context field denying every request is a real
misconfiguration — see §3) and `NoInterceptorFound` (documented in the variant as
almost certainly a programming error). The match is exhaustive over the subsystem
variants and falls through to *captured*, so a new variant is reported by default
rather than silently dropped. Expected errors are still logged at `debug` and are
returned to the caller unchanged — only the Sentry error stream is narrowed.

`EXO_SENTRY_CAPTURE_EXPECTED_ERRORS=true` restores the previous behaviour per
environment, which is the env flag this section asked for. Reconciling the name
with the Deno path's `SENTRY_CAPTURE_ERROR_RESULTS` is still open.

**Also done.** `capture_graphql_error` now tags `graphql.operation` and
`client.user_agent`. Both are read from the request rather than the resolved
document, so they survive a validation failure — the case that needed them most,
since a query that fails validation never produces a document to read an operation
name from. `route` takes the body and parses `OperationsPayload` itself instead of
going through `resolve_in_memory`, because `take_body` yields `Null` on a second
call and the name cannot be recovered after resolution. The now-unreachable
`resolve_in_memory` wrapper is removed (it was never re-exported from `lib.rs`) and
its `resolver::resolve_in_memory` span moves to `resolve_in_memory_for_payload`
under the same name, so existing traces are unchanged.

**Also.** `capture_graphql_error` tags `graphql.path`, `http.method`, `error.kind`
and `request_id`, but not the **GraphQL operation name**. `graphql.path` is always
`/graphql`, so the two loudest production issues cannot be attributed to an
operation or a caller without guessing. Adding the operation name — and a client or
user-agent tag — would make them diagnosable.

**Workaround in use.** `vreps-exo` blanks `SENTRY_DSN` in its local env overlay
(vreps-exo#311/#315) so local development stops reporting into the shared project.
That removes the local noise; the expected-outcome noise from staging and
production remains, tracked in vreps-exo#312.

## 10. Access solver: comparison against an absent optional context field compiled to `IS NULL` — shipped in v0.34.1 (PR #71)

**Status:** fixed in v0.34.1 (PR #71, merged 2026-09-29). Each deployment is
protected once it runs an engine at v0.34.1 or later.
**Found:** 2026-09-29, Neon Auth proving run (jrnba.app#633)

When an access expression compared a column to an *optional* context field
whose source was absent (no JWT, or a token without the claim), the compiled
SQL matched rows where the column IS NULL instead of failing closed:

- `self.owner_uuid == AuthContext.userId` with no userId matched every `teams`
  row whose `owner_uuid` IS NULL. `!=` had the dual hole (`IS NOT NULL`).
- Inside nested `some(...)` chains, the same leaf admitted the enclosing row.
  `users` rows, emails included, were readable with `x-hasura-role: public`.

**Cause.** `extract_context_field` (`FieldType::Optional` arm) mapped an absent
source to `Some(Val::Null)` rather than `None`, and the postgres solvers treated
that as an ordinary null literal. Non-optional fields extract as `None` and
already failed closed, so the solver tests (all built on non-optional fields)
never caught it.

**Fix.** A null-valued context selection is tracked as `ContextNull` in the
database and precheck solvers. Against a column, or a precheck path or
predicate, it fails closed for every operator. Against another value it still
behaves as null, so the documented `AuthContext.id == null` anonymity idiom keeps
granting, and explicit `self.field == null` literals keep `IS NULL` semantics.
Regression tests: `optional_context_null_fails_closed`,
`optional_context_null_value_comparisons`, `null_literal_keeps_is_null_semantics`.

**Consumer impact.** Failing closed broke vreps-exo's sign-in operations, which
re-read `user` as the still-anonymous caller. vreps-exo#405 handles that with
`fetchSignInUserRecord`, so that code must ship together with an engine at
v0.34.1 or later. The policy-side guard tried first, vreps-exo#406, was closed
as superseded.

## 11. Node-compat calls abort the server: the Deno worker has no `NodeResolver`

**Status:** open. vreps-exo#420 works around it by pinning and locking npm deps.
**Found:** 2026-10-01. A vreps-exo staging deploy crash-looped on its first `/healthz` (Sentry VREPS-EXO-C2/C3)

`libs/exo-deno/src/deno_module.rs` builds the worker with
`node_services: Default::default()` in `worker_service_options`, so no
`NodeResolver` or `PackageJsonResolver` is ever put in the op state. Several
`deno_node` ops borrow one unconditionally. When JS reaches one, `OpState::borrow`
panics inside a V8 callback, the panic cannot unwind, and the whole `exo-server`
process aborts with SIGABRT:

```
panicked at deno_core-0.362.0/gotham_state.rs:74:3:
required type Arc<node_resolver::resolution::NodeResolver<...>> is not present in GothamState container
panic in a function that cannot unwind
thread caused non-unwinding panic. aborting.
```

Verified on `exo-server` v0.34.1. Each of these, inside a `try/catch` in a `@deno`
module, aborts the server on its first call:

- `createRequire(Deno.cwd() + "/noop.js")("some-missing-pkg")`: bare-specifier
  `require()` reaches `op_require_resolve_deno_dir`. Plain Deno 2.5.4 throws a
  catchable "Cannot find module".
- `util.deprecate(fn, "msg")()`: the warning check calls
  `op_node_call_is_from_dependency`.
- `Buffer(4)` without `new`: same op, via `showFlaggedDeprecation`.

Bundling makes this worse. Every module is bundled into one `file:///main.js`,
so frames from npm dependencies look like user code, and the "is this a
dependency?" check always takes the borrowing path.

**Why it matters.** Third-party code does all three routinely. @sentry/deno 11.2.0
added a Hono integration that runs `createRequire(...)("hono/deno")` and catches
the failure. Merely loading it took staging down, because the module loads on the
first health check. One request should never be able to kill the process, and a
JS `try/catch` should be able to contain a failed `require()`.

**Fix.** Populate `node_services` with a real `NodeResolver` and
`PackageJsonResolver`, built over `RealSys`, an empty npm resolver and the
bundle's root. Then these ops behave as in Deno: a missing package throws
"Cannot find module", and deprecation checks return a boolean. A side effect is
that deprecation warnings from bundled dependencies will print, since nothing in
`main.js` counts as an npm package. That's harmless. Regression test: a
`test_js` module per trigger above, asserting the call returns or throws inside
JS and the worker keeps serving.

**Workaround in use.** vreps-exo pins every `npm:` import to an exact version,
and its Dockerfile hands `deno.json` + `deno.lock` to `exo build`, so the bundle
is reproducible. A unit test (`tests/unit/npm-specifiers-pinned.test.ts`)
enforces both. Every npm dependency bump still needs a smoke run on
`exo-server`: a module that loads the new version must survive its first call.

## 12. Deno operations die at the database's idle-in-transaction timeout — shipped in v0.34.3 (PR #75)

**Status:** fixed in v0.34.3 (PR #75). Each deployment is protected once it runs an
engine at v0.34.3 or later.
**Found:** 2026-10-15, vreps-exo reporting stack (exo#543–#547): `runNightlyReporting`
on the `neon-tests` CI job

A Deno operation that injected a context with a `@query` field, then ran longer than
the database's `idle_in_transaction_session_timeout` (30s on vreps-exo's databases,
migration `20260721120000000_set_db_timeouts`), failed with
`[{"message":"Internal server error"}]`. The resolver's own writes had already
committed. The logs showed:

```
FATAL:  terminating connection due to idle-in-transaction timeout   (Postgres)
WARN deadpool.postgres: Connection error: db error                  (exo-server)
```

**Cause.** The engine opened the request transaction at the request's first SQL
statement, even a read:

- `deno-graphql-resolver` calls `ensure_transaction()` for every Deno operation. That
  sets a sticky flag on the request's `TransactionHolder`, and while the flag is set,
  every statement opens or joins the transaction.
- Extracting a `@query` context field (vreps-exo's `AuthContext.userEmail` →
  `resolveAuthEmail`) runs a query through the same holder before the JavaScript
  starts. So the first statement was a `SELECT` that ran
  `START TRANSACTION; SELECT email, email_verified_at FROM users …` on the engine's
  pooled connection.
- The resolver then did its real work on its own postgres.js pool. The engine
  connection sat idle in the open transaction until the resolver returned.
- Past the timeout, Postgres killed the connection. The final `COMMIT` in
  `resolve_in_memory_for_payload` failed, and the client got "Internal server error".

Any Deno operation that reads through the engine and then does more than 30s of
external work hits the same failure, with or without a context.

**Fix.** The request transaction now begins at the first *write*:

- `TransactionScript::is_read_only` is true only for a single plain `SELECT`. Inserts,
  updates, deletes, CTEs, template and dynamic steps, and the prechecks that guard a
  write all count as writes.
- `TransactionState::execute_work` routes work through `should_use_transaction`.
  Once the transaction is open, everything joins it. A multi-step script always uses
  it. When the flag is set, only a write opens it, and reads before the first write
  run in autocommit on the same client.

This keeps the re-entrant guarantees:

- Every write is still inside the one transaction, so a failing Deno resolver or a
  failing field of a multi-field document still rolls everything back.
- Reads after the first write join the transaction, so they see the request's
  uncommitted rows. Context extracted after a write also sees them.

Moving the earlier reads out of the transaction loses nothing under the default
READ COMMITTED isolation, where each statement takes a fresh snapshot anyway.

Regression tests:

- the `deno-lazy-transaction` integration test, with a 1s timeout. It fails on
  v0.34.2 and passes on v0.34.3. It covers context then sleep; read, sleep, write;
  and read, write, read, fail (read-your-writes and rollback).
- `transaction_routing` and the `*_is_read_only` / `*_is_not_read_only` unit tests

**Still true.** A Deno operation that writes through the engine and then runs past
the timeout still dies. Atomicity needs the transaction open until the resolver
returns. Long work must be chunked.

Two assumptions:

- the database runs the default isolation level. Under `REPEATABLE READ`, reads before
  the first write no longer share the write's snapshot.
- `SELECT`s have no side effects. A read that calls a volatile, writing function
  through a view would now autocommit.

The engine still holds one pooled client for the whole request, so pool pressure is
unchanged. The client is now idle, not idle in transaction.

**Consumer impact.** None required: the fix only changes when `BEGIN` is sent.
vreps-exo keeps the nightly runner's time budget and resume cursor (exo#543), and the
web cron route loops on that cursor, as defence in depth. `@query` context reads no
longer start the 30s clock.

## 13. A request that omits a declared nullable variable is rejected — shipped in v0.34.4

**Status:** fixed in v0.34.4 by cherry-picking upstream `980947bc` ("fix: accept
omitted nullable arguments and variables per GraphQL spec", exograph #2101) onto
the fork. The fork's enum / input-object variable coercion (kept in
`coerce_variable_value`) and its "missing optional Deno arg → null, missing
required → InvalidArgument" rule are preserved on top of it.
**Found:** 2026-10-13 (coach skill-tree submit), again 2026-10-16 (the app's
leaderboard query)

Before the fix, `OperationValidator::var_value` looked the variable up in the
request's `variables` map and returned `ValidationError::VariableNotFound` when
it was absent — for every declared variable, nullable or not, default or not:

```
Variable 'source_type' not found
```

The spec (and every GraphQL client) treats an omitted nullable variable as
"not provided": the argument is left out, or the declared default applies.
JSON drops `undefined`, so `{ source_type: undefined }` is omitted; a generated
client that serializes only assigned fields (AutoGQL's `ShouldSerialize*`)
hits this on any optional filter it leaves unset, and the error reads like a
typo in the client rather than an engine rule.

`var_value` now returns `Option<ConstValue>`: a provided value is coerced
against the declared type; an absent one takes the declared default, is `None`
when the type is nullable, and errors only when it is non-null. The arguments
validator treats an absent variable like an omitted argument (spec 6.4.1):
default value if declared, otherwise absent for nullable, error for non-null.
Covered by `integration-tests/services/basic/tests/nullable-args.exotest`.

The explicit-null workarounds in `vreps-web` (#949) and `playbook-git` (#5915)
remain harmless and can stay. Deployments are protected once `EXOGRAPH_TAG`
reaches v0.34.4.

## 14. Limits on document nesting and fragment spreads — added in v0.34.5

**Status:** added in v0.34.5. Details are tracked privately.

Three limits on GraphQL documents, each settable by an environment variable:

- `EXO_MAX_DOCUMENT_DEPTH` (default 64): the deepest bracket nesting (`{`, `[` and
  `(` together, outside strings and comments), checked on the document text before
  parsing.
- `EXO_MAX_FRAGMENT_DEPTH` (default 32): the most fragment spreads on any path of a
  document, checked where the validator follows spreads.
- `EXO_MAX_FRAGMENT_SPREADS` (default 1000): the most fragment spreads expanded
  while validating one operation.

A document over a limit gets an ordinary validation error that names the limit.
See `docs/docs/cli-reference/environment.md`.

Separately: that page says `EXO_MAX_SELECTION_DEPTH` defaults to 15, but
`query_depth_limits` in `graphql-router/src/system_loader.rs` uses 5.
