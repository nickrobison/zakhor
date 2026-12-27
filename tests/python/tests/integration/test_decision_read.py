"""E2E tests for the decision read MCP tools (#116).

`list_decisions` is the agent-side ADR index — numbered, scoped, filterable.
`get_decision` resolves a decision by URI or by human code
(`repository_uri` + `number`, the `ADR-0007`-style lookup). Both flows run
against the real server through the MCP client session fixture.
"""

from __future__ import annotations

import pytest

from mcp import ClientSession

from mcp_helpers import record_decision


@pytest.mark.asyncio
async def test_list_decisions_returns_numbered_summaries(
    mcp_session: ClientSession,
) -> None:
    """list_decisions: scoped by repository, carries number + human code."""
    result = await record_decision(
        mcp_session,
        context="Read flow context",
        decision="Adopt numbered ADRs — ListReadTokenOne",
        alternatives=["Use CSV notes"],
        rationale="Numbers beat timestamps for citation",
        repository_uri="http://zakhor/ns/repository/read-flow",
    )
    decision_uri = result["decision_uri"]

    listed = await mcp_session.call_tool(
        "list_decisions",
        {"repository_uri": "http://zakhor/ns/repository/read-flow", "limit": 10},
    )
    data = _payload(mcp_session, listed)
    rows = [d for d in data["decisions"] if d["id"] == decision_uri]
    assert len(rows) == 1, f"scoped list must contain the decision: {data}"
    assert rows[0]["number"] == 1, f"decision must carry number 1: {rows[0]}"
    assert rows[0]["code"] == "read-flow-0001", (
        f"code derives from repo slug: {rows[0]}"
    )

    # The unscoped list still finds it, and the status filter works.
    all_listed = await mcp_session.call_tool(
        "list_decisions",
        {"status": "proposed", "limit": 50},
    )
    all_data = _payload(mcp_session, all_listed)
    assert any(d["id"] == decision_uri for d in all_data["decisions"]), (
        f"unscoped proposed list must contain the decision: {all_data}"
    )


@pytest.mark.asyncio
async def test_get_decision_by_uri_returns_full_snapshot(
    mcp_session: ClientSession,
) -> None:
    """get_decision: URI lookup returns narrative fields and related links."""
    result = await record_decision(
        mcp_session,
        context="Get flow context",
        decision="Adopt typed search results — GetReadTokenOne",
        alternatives=["String heuristics"],
        rationale="Typed cards beat guessing",
        repository_uri="http://zakhor/ns/repository/get-flow",
    )
    decision_uri = result["decision_uri"]

    fetched = await mcp_session.call_tool(
        "get_decision", {"decision_uri": decision_uri}
    )
    data = _payload(mcp_session, fetched)
    assert data["id"] == decision_uri, f"got: {data}"
    assert data["outcome"].endswith("GetReadTokenOne"), f"got: {data}"
    assert data["status"] == "proposed", f"got: {data}"
    assert data["alternatives"] == ["String heuristics"], f"got: {data}"
    assert data["number"] == 1, f"got: {data}"
    assert data["code"] == "get-flow-0001", f"got: {data}"
    assert data["repository_uri"] == "http://zakhor/ns/repository/get-flow"
    assert data["superseded_by"] == [], f"got: {data}"


@pytest.mark.asyncio
async def test_get_decision_resolves_human_code(
    mcp_session: ClientSession,
) -> None:
    """get_decision: repository_uri + number resolves the ADR-0007-style code."""
    record = await record_decision(
        mcp_session,
        context="Code resolution context",
        decision="Cite decisions by number — CodeReadTokenOne",
        alternatives=["Cite by uuid"],
        rationale="Human codes are speakable",
        repository_uri="http://zakhor/ns/repository/code-resolution",
    )
    decision_uri = record["decision_uri"]

    fetched = await mcp_session.call_tool(
        "get_decision",
        {
            "repository_uri": "http://zakhor/ns/repository/code-resolution",
            "number": 1,
        },
    )
    data = _payload(mcp_session, fetched)
    assert data["id"] == decision_uri, f"code resolution must hit the decision: {data}"
    assert data["number"] == 1, f"got: {data}"
    assert data["code"] == "code-resolution-0001", f"got: {data}"


@pytest.mark.asyncio
async def test_get_decision_rejects_ambiguous_lookup(
    mcp_session: ClientSession,
) -> None:
    """Passing both lookup shapes is a clean error, not a silent pick."""
    result = await mcp_session.call_tool(
        "get_decision",
        {
            "decision_uri": "urn:uuid:11111111-2222-3333-4444-555555555555",
            "repository_uri": "http://zakhor/ns/repository/whatever",
            "number": 1,
        },
    )
    assert result.isError, "an ambiguous lookup must be rejected"
    text = "".join(c.text for c in result.content if hasattr(c, "text"))
    assert "exactly one lookup" in text, f"error should name the problem: {text}"


@pytest.mark.asyncio
async def test_list_decisions_rejects_unknown_status(
    mcp_session: ClientSession,
) -> None:
    """A filter that cannot exist is a caller error, not an empty set."""
    result = await mcp_session.call_tool(
        "list_decisions", {"status": "active", "limit": 10}
    )
    assert result.isError, "legacy active status must be rejected"
    text = "".join(c.text for c in result.content if hasattr(c, "text"))
    assert "invalid status" in text, f"error should name the filter: {text}"


def _payload(session: ClientSession, result) -> dict:
    from mcp.types import TextContent

    for content in result.content:
        if isinstance(content, TextContent):
            import json

            return json.loads(content.text)
    raise AssertionError(f"No TextContent found in result: {result}")
