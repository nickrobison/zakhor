"""Shared plumbing for the MCP integration test modules.

The MCP result handling (text extraction, JSON parsing) and the
store/traverse/decision tool-call patterns repeat across the integration
suites; this module is their single definition so duplicated-line gates
stay clean and the call sites stay terse.
"""

from __future__ import annotations

import json
import logging
from typing import Any

import pytest
from mcp import ClientSession
from mcp.types import CallToolResult, TextContent
from SPARQLWrapper import JSON, SPARQLWrapper

logger = logging.getLogger(__name__)

# ---------------------------------------------------------------------------
# Ontology / namespace URIs
# ---------------------------------------------------------------------------

# Tracker resolves nie: to its own NIE namespace at store time; use the
# tracker-resolved URIs for SPARQL and predicate matching.
NIE = "http://tracker.api.gnome.org/ontology/v3/nie#"
RDF = "http://www.w3.org/1999/02/22-rdf-syntax-ns#"
RDFS = "http://www.w3.org/2000/01/rdf-schema#"
DCTERMS = "http://purl.org/dc/terms/"
SKOS = "http://www.w3.org/2004/02/skos/core#"
PROV = "http://www.w3.org/ns/prov#"
ZAKHOR = "http://zakhor/ns/"
NRL = "http://tracker.api.gnome.org/ontology/v3/nrl#"

# Endpoint-gated SPARQL tests cannot pass as designed: zakhor's embedded
# Tracker DB is not visible to an external HTTP SPARQL endpoint and
# tinysparql's HTTP endpoint is read-only (#103). The marker is defined
# once here and applied to every test that needs a live endpoint.
sparql_endpoint_xfail = pytest.mark.xfail(
    strict=True,
    reason="cannot pass as designed — zakhor's embedded Tracker DB is not visible "
    "to an external HTTP SPARQL endpoint and tinysparql's HTTP endpoint is "
    "read-only (see #103)",
)


# ---------------------------------------------------------------------------
# MCP result plumbing
# ---------------------------------------------------------------------------


def get_text(result: CallToolResult) -> str:
    """Extract text content from a tool call result."""
    for content in result.content:
        if isinstance(content, TextContent):
            return content.text
    msg = f"No TextContent found in result: {result}"
    raise AssertionError(msg)


def parse_json(text: str) -> dict:
    """Parse JSON from tool result text, handling embedded JSON blocks."""
    try:
        return json.loads(text)
    except json.JSONDecodeError:
        pass
    for line in text.split("\n"):
        line = line.strip()
        if line.startswith("{"):
            try:
                return json.loads(line)
            except json.JSONDecodeError:
                continue
    raise ValueError(f"Cannot parse JSON from: {text[:200]}")


async def call_tool(
    mcp_session: ClientSession, name: str, arguments: dict[str, Any]
) -> dict:
    """Call an MCP tool and return its parsed JSON payload."""
    result = await mcp_session.call_tool(name, arguments)
    return parse_json(get_text(result))


async def store_observation(
    mcp_session: ClientSession,
    text: str,
    entities: list[dict] | None = None,
    relations: list[dict] | None = None,
) -> dict:
    """Store an observation and return the tool's parsed JSON payload."""
    return await call_tool(
        mcp_session,
        "store_observation",
        {
            "text": text,
            "entities": entities or [],
            "relations": relations or [],
        },
    )


async def traverse_triples(
    mcp_session: ClientSession, start_id: str, depth: int = 1
) -> list[dict]:
    """Traverse the graph from ``start_id`` and return its triples."""
    data = await call_tool(
        mcp_session,
        "traverse_graph",
        {"start_id": start_id, "depth": depth, "edge_types": []},
    )
    return data["triples"]


async def record_decision(
    mcp_session: ClientSession,
    context: str,
    decision: str,
    alternatives: list[str],
    rationale: str,
    repository_uri: str | None = None,
) -> dict:
    """Record a decision and return the tool's parsed JSON payload."""
    return await call_tool(
        mcp_session,
        "record_decision",
        {
            "context": context,
            "decision": decision,
            "alternatives": alternatives,
            "rationale": rationale,
            "repository_uri": repository_uri,
        },
    )


def sparql_bindings(sparql_client: SPARQLWrapper, query: str) -> list[dict]:
    """Run a SPARQL SELECT through the endpoint and return result bindings."""
    sparql_client.setQuery(query)
    sparql_client.setReturnFormat(JSON)
    raw = sparql_client.query().convert()
    return raw.get("results", {}).get("bindings", [])


def assert_plain_text_content_queryable(
    sparql_client: SPARQLWrapper, obs_uri: str, test_text: str
) -> None:
    """Assert an endpoint SELECT finds ``test_text`` as the observation's content."""
    query = f"""
    PREFIX nie: <{NIE}>
    SELECT ?text WHERE {{
        <{obs_uri}> nie:plainTextContent ?text .
    }}
    """
    bindings = sparql_bindings(sparql_client, query)
    assert len(bindings) >= 1, (
        f"No SPARQL results for nie:plainTextContent on {obs_uri}"
    )
    text_val = bindings[0].get("text", {}).get("value", "")
    assert test_text in text_val, (
        f"Expected '{test_text}' in SPARQL result, got: '{text_val}'"
    )


def assert_decision_model_properties(
    triples: list[dict], decision_uri: str, alternatives: list[str]
) -> None:
    """Assert the context/rationale/alternative predicates on a decision's triples."""
    # zakhor:decisionContext
    context_triples = [
        t
        for t in triples
        if t["subject"] == decision_uri and t["predicate"] == f"{ZAKHOR}decisionContext"
    ]
    assert len(context_triples) >= 1, f"Expected zakhor:decisionContext, got: {triples}"

    # zakhor:decisionRationale
    rationale_triples = [
        t
        for t in triples
        if t["subject"] == decision_uri
        and t["predicate"] == f"{ZAKHOR}decisionRationale"
    ]
    assert len(rationale_triples) >= 1, (
        f"Expected zakhor:decisionRationale, got: {triples}"
    )

    # zakhor:alternative for each alternative
    alt_triples = [
        t
        for t in triples
        if t["subject"] == decision_uri and t["predicate"] == f"{ZAKHOR}alternative"
    ]
    assert len(alt_triples) >= len(alternatives), (
        f"Expected {len(alternatives)} alternative triples, "
        f"got {len(alt_triples)}: {alt_triples}"
    )
