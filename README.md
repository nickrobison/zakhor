# Zakhor

MCP (Model Context Protocol) server for persistent memory backed by GNOME Tracker SPARQL storage.

## Overview

Zakhor exposes a Tracker SPARQL database through the MCP protocol, giving AI agents
persistent read/write access to knowledge stored in Tracker's RDF store. Each memory
is stored as a [NIE](https://en.wikipedia.org/wiki/Nepomuk) information element with
plain-text content.

## Prerequisites

- Rust 1.85+ (2024 edition)
- GNOME Tracker 3 (`tracker3`) — typically pre-installed on GNOME desktops
- Running Tracker endpoint (`tracker3 endpoint`) on the same machine
  - Zakhor reads `TRACKER_ENDPOINT` env var or defaults to `http://127.0.0.1:7878`

## Usage

```bash
# Start with default DB path (./zakhor-db/) over stdio:
cargo run

# Start with a specific DB path:
cargo run -- --db-path /path/to/db

# Start with a custom config file:
cargo run -- --config /path/to/zakhor.toml

# Or set via env var:
ZAKHOR_DB_PATH=/path/to/db cargo run

# Start over MCP Streamable HTTP/SSE:
cargo run -- --http
```

By default, stdio mode listens on stdin/stdout. Use `--http` to expose both
MCP tools and REST API endpoints on a single HTTP server at `http://127.0.0.1:3000`.

HTTP configuration can be overridden with environment variables:

- `ZAKHOR_HTTP_HOST` — bind host, default `127.0.0.1`
- `ZAKHOR_HTTP_PORT` — bind port, default `3000`
- `ZAKHOR_HTTP_AUTH_TOKEN` — bearer token protecting `/api/v1` (all routes except `/health`). Unset = no authentication.
- `ZAKHOR_HTTP_ALLOWED_ORIGINS` — comma-separated list of CORS origins (e.g. `http://localhost:5173`). Default: empty, so no cross-origin access is granted (the bundled UI is same-origin).

Example:

```bash
ZAKHOR_HTTP_HOST=0.0.0.0 ZAKHOR_HTTP_PORT=4000 cargo run -- --http
```

Authentication and CORS: when `ZAKHOR_HTTP_AUTH_TOKEN` is set, every `/api/v1`
request (except `/api/v1/health`) must carry `Authorization: Bearer <token>` and
is otherwise rejected with `401`. Binding a non-loopback address without a token
is rejected at startup. The Swagger UI (`/api/v1/docs`) and OpenAPI document stay
reachable without a token.

Once running in HTTP mode, the server exposes:
- MCP tools at `/mcp` via Streamable HTTP/SSE
- REST API at `/api/v1/` (with OpenAPI docs at `/api/v1/docs`)

Once running, the MCP server listens on stdin/stdout or HTTP/SSE — connect any
MCP-compatible host (Claude Desktop, OpenCode, etc.) to use the tools.

## Configuration

Zakhor discovers its TOML config file with the following precedence (first match wins):

1. `-c/--config PATH` — explicit path. Required to exist; a missing explicit path is an error.
2. `./zakhor.toml` — working-directory config (legacy). Existing local setups keep working because the working directory is checked before XDG.
3. `$XDG_CONFIG_HOME/zakhor/zakhor.toml` (default `~/.config/zakhor/zakhor.toml`) — user config.
4. No file found — built-in defaults plus `ZAKHOR_*` environment variables are used.

### Model Cache

FastEmbed (embeddings) and GLiNER (extraction) share a single model cache directory so
neither re-downloads its ONNX model when the other's cache moves:

- Default: `$XDG_CACHE_HOME/zakhor/models` (i.e. `~/.cache/zakhor/models`).
- Override via `[models] cache_dir = "..."` in the config file, or the
  `ZAKHOR_MODELS_CACHE_DIR` environment variable.
- GLiNER-specific legacy knobs still work at lower precedence:
  `[extraction] model_dir` beats `[models].cache_dir`, and the `HF_HUB_CACHE`
  environment variable is still honored as a further fallback.

### Entity Extraction

`extract_and_store` runs end to end: it extracts entities and the relations
between them from the input text via the GLiNER ONNX model and stores the
observation. Two independent defects had broken it, both now fixed in the
forked binding (`nickrobison/gline-rs`, branch `relex-decode`) and the model
artifact:

1. **Decoder contract mismatch.** The shipped `UniEncoderSpanRelex` export lays
   `logits` out as `(batch, sequence_length, num_ent_classes, num_idx_classes)`,
   which no stock `gline-rs` decoder could read. The fork decodes that layout.
2. **Baked relation outputs.** Even with the right decoder, the original
   export's relation outputs (`rel_logits`, `rel_idx`, `rel_mask`) are useless:
   the pair-building step is data-dependent, so the ONNX tracer froze `rel_idx`
   (all `-1`) and `rel_mask` (all `false`) into constants at export time. No
   runtime can extract relations from that graph. The corrected
   `model_static.onnx` export of the same weights takes the entity slots as
   inputs (`span_idx`, `span_mask`) and scores every ordered pair of the fixed
   slot set; the binding's `RelexRunner` fills those slots from the decoded
   entities in a second pass.

Model resolution prefers `model_static.onnx` and falls back to the legacy
`model.onnx`, which still works for entity extraction but runs in a degraded
mode (relations always come back empty — a warning is logged at startup). If
extraction ever fails again, the error names the model's actual signature and
the layouts the binding expects, rather than a bare `unexpected logits shape`.

When extraction is unavailable, use `store_observation` and pass `entities` and
`relations` explicitly — that path works and is covered by tests.

### Semantic Search

Semantic (embedding) search is **disabled by default**, so `search_hybrid` ranks
lexically only until you opt in. It reports a `warning` when it is running in
that degraded mode.

To enable it, set the following in `zakhor.toml` and restart the server:

```toml
[embedding]
enabled = true
```

The first search after startup loads the `Xenova/bge-small-en-v1.5` model
(~70 MB, cached in the shared model cache directory above) and can take several
seconds. Populate the index from existing memories with `rebuild_indexes`.

### Environment Variables

| Variable | Effect |
|----------|--------|
| `ZAKHOR_DB_PATH` | Override the Tracker DB path |
| `ZAKHOR_HTTP_HOST` | HTTP bind host (default `127.0.0.1`) |
| `ZAKHOR_HTTP_PORT` | HTTP bind port (default `3000`) |
| `ZAKHOR_HTTP_AUTH_TOKEN` | Bearer token for `/api/v1` (except `/health`); unset = no auth |
| `ZAKHOR_HTTP_ALLOWED_ORIGINS` | Comma-separated CORS origins (default: deny cross-origin) |
| `ZAKHOR_MODELS_CACHE_DIR` | Override the shared model cache directory (same as `[models].cache_dir`) |

Any other `ZAKHOR_*` variable maps its remainder (after the prefix, underscores
converted to dots) onto the nested config section, e.g.
`ZAKHOR_LLM_ENDPOINT` overrides `[llm] endpoint`, or
`ZAKHOR_EXTRACTION_ENTITY_THRESHOLD` overrides `[extraction] entity_threshold`.
Malformed TOML config files are a hard error at startup; out-of-range values
(failing confidence/threshold/weight checks, bad ports, empty `http.host`, zero background workers,
non-loopback binds without `http.auth_token`, malformed `http.allowed_origins`)
also fail loudly instead of silently falling back to defaults.

The SQLite/graph database path (`[database] path`, default `./zakhor-db`) intentionally
stays where it is and is not moved under XDG.


### MCP Tools

| Tool | Args | Description |
|------|------|-------------|
| `store_observation` | `text`, `entities`, `relations` | Store an observation plus its entities and relations. All three are required. `entities` is an array of `{uri, label}`; `relations` is an array of `{subject_uri, predicate_uri, object_uri, label}` |
| `extract_and_store` | `uri`, `text` | Auto-extracts entities and relations from text (GLiNER ONNX) and stores them; reports the number of entities and relations extracted |
| `query_entities` | `pattern`, `limit` | Query entities by label pattern in the knowledge graph |
| `traverse_graph` | `start_id`, `depth`, `edge_types` | Traverse memory-graph edges from a node. All three are required; `edge_types` is an array of predicate IRIs (pass `[]` for no filter). Expansion follows only the Zakhor memory vocabulary, so schema and ontology axioms are not walked. Results are capped, and the response's `truncated` flag is `true` when the cap was hit — meaning the result set is incomplete |
| `search_hybrid` | `query`, `limit` | Lexical (BM25) plus optional semantic (embedding) search fused with RRF. Returns a `warning` when semantic search is disabled and ranking is lexical-only |
| `record_decision` | `context`, `decision`, `alternatives`, `rationale`, `project_uri?` | Record a decision with context and rationale, optionally linked to a project |
| `rebuild_indexes` | none | Rebuild all search indexes from Tracker |
| `create_project` | `name`, `description?` | Create a project node and return its URI |
| `link_to_project` | `entity_uri`, `project_uri` | Link an entity or decision to a project (`zakhor:belongsToProject`) |
| `create_repository` | `name`, `description?` | Create a repository node and return its URI |
| `link_to_repository` | `entity_uri`, `repository_uri` | Link an entity to a repository (`zakhor:belongsToRepository`) |

Admin tools (`admin_rebuild_indexes`, `admin_inject_tool_call`) are registered
only when the server runs with `--ephemeral`.

## Architecture

```
┌────────────────────┐     MCP stdio or Streamable HTTP/SSE     ┌──────────────┐
│  MCP Host          │ ◄──────────────────────────────────────► │   Zakhor     │
│  (Claude, OpenCode)│                                           │  (rmcp)      │
└────────────────────┘                                           └──────┬───────┘
                                                                        │
                                                               spawn_blocking
                                                                        │
                                                                 ┌──────┴───────┐
                                                                 │ tracker-rs   │
                                                                 │ (SPARQL FFI) │
                                                                 └──────┬───────┘
                                                                        │
                                                                 ┌──────┴───────┐
                                                                 │ GNOME Tracker│
                                                                 │  SPARQL DB   │
                                                                 └──────────────┘
```

## Project Structure

```
crates/
├── zakhor-common/    — Shared config, error types, vocab/URI constants
├── zakhor-storage/   — SPARQL CRUD, schema, tracker_db (GNOME Tracker FFI)
├── zakhor-search/    — Lexical (Tantivy) + semantic (fastembed) search, index sync
├── zakhor-model/     — Ingestion pipeline, extraction (GLiNER), decision model, ranking
├── zakhor-code/      — Code indexing (symbol extraction, container tracking)
└── zakhor-api/       — MCP server, HTTP REST API, tool handlers
src/main.rs           — Root binary entry point (CLI args, tracing init)
```

## Development

```bash
cargo check        # Static analysis
cargo test         # Run unit tests
cargo clippy       # Lint
cargo build        # Release build: cargo build --release
```

### Integration Tests

Python integration tests are in [`tests/python/`](tests/python/) and exercise the full
MCP tool surface against a live Zakhor server. They require a debug build, Python 3.12+,
and the `uv` package manager.

```bash
# Prerequisite: compile the debug binary
cargo build

# Run full integration test suite (via Make):
make test-integration

# Or run directly:
./tests/python/run_tests.sh

# Filter by test keyword:
./tests/python/run_tests.sh traverse

# Pass extra arguments to pytest:
./tests/python/run_tests.sh -- -x --tb=short
```

Each integration test starts an ephemeral Zakhor server on a random port, runs
assertions over MCP and SPARQL, and tears down the server afterward. The suite
requires a running Tracker SPARQL endpoint (`tracker3 endpoint` or `tinysparql`).

See [`tests/python/pyproject.toml`](tests/python/pyproject.toml) for test configuration and dependencies.
