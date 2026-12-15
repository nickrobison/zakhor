"""HTTP API hardening tests (#101).

Tests:
    - Bearer-token auth on /api/v1/decisions (401 without, 200 with)
    - /api/v1/health stays reachable without auth (never 401)
    - CORS allow-list: disallowed origins get no access-control-allow-origin,
      allowed origins do

The server is started with ``ZAKHOR_HTTP_AUTH_TOKEN`` and
``ZAKHOR_HTTP_ALLOWED_ORIGINS`` set; both contracts are exercised against the
same server instance.
"""

from __future__ import annotations

from typing import AsyncIterator

import httpx
import pytest
import pytest_asyncio

AUTH_TOKEN = "testtoken"
ALLOWED_ORIGIN = "http://localhost:5173"
DISALLOWED_ORIGIN = "http://evil.example"


@pytest.fixture
def http_hardening_env(monkeypatch: pytest.MonkeyPatch) -> None:
    """Set the HTTP hardening env vars before the server fixture copies them."""
    monkeypatch.setenv("ZAKHOR_HTTP_AUTH_TOKEN", AUTH_TOKEN)
    monkeypatch.setenv("ZAKHOR_HTTP_ALLOWED_ORIGINS", ALLOWED_ORIGIN)


@pytest_asyncio.fixture
async def hardened_server(
    http_hardening_env: None, zakhor_server: str
) -> AsyncIterator[str]:
    """Yield the zakhor URL with auth-token and CORS allow-list env applied.

    Depending on ``http_hardening_env`` first guarantees the env vars are set
    before ``zakhor_server`` reads ``os.environ`` to launch the subprocess.
    """
    yield zakhor_server


def _api_base(mcp_url: str) -> str:
    """Derive the /api/v1 base URL from an MCP /mcp URL."""
    assert mcp_url.endswith("/mcp")
    return mcp_url[: -len("/mcp")] + "/api/v1"


# ---------------------------------------------------------------------------
# Auth
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_decisions_without_token_is_unauthorized(
    hardened_server: str,
) -> None:
    """GET /decisions with no Authorization header must be rejected (401)."""
    async with httpx.AsyncClient(timeout=httpx.Timeout(10.0)) as client:
        resp = await client.get(f"{_api_base(hardened_server)}/decisions")
    assert resp.status_code == 401


@pytest.mark.asyncio
async def test_decisions_with_wrong_token_is_unauthorized(
    hardened_server: str,
) -> None:
    """A wrong bearer token must not be accepted."""
    async with httpx.AsyncClient(timeout=httpx.Timeout(10.0)) as client:
        resp = await client.get(
            f"{_api_base(hardened_server)}/decisions",
            headers={"Authorization": "Bearer not-the-token"},
        )
    assert resp.status_code == 401


@pytest.mark.asyncio
async def test_decisions_with_bearer_token_is_authorized(
    hardened_server: str,
) -> None:
    """GET /decisions with the correct bearer token must succeed (200)."""
    async with httpx.AsyncClient(timeout=httpx.Timeout(10.0)) as client:
        resp = await client.get(
            f"{_api_base(hardened_server)}/decisions",
            headers={"Authorization": f"Bearer {AUTH_TOKEN}"},
        )
    assert resp.status_code == 200


@pytest.mark.asyncio
async def test_health_without_token_is_never_unauthorized(
    hardened_server: str,
) -> None:
    """Health must stay reachable without auth: 200 or 503, never 401.

    Liveness/readiness probes (and conftest's own readiness check) cannot
    carry the token, so an auth requirement here would break server startup
    detection.
    """
    async with httpx.AsyncClient(timeout=httpx.Timeout(10.0)) as client:
        resp = await client.get(f"{_api_base(hardened_server)}/health")
    assert resp.status_code != 401
    assert resp.status_code in (200, 503)


# ---------------------------------------------------------------------------
# CORS allow-list
# ---------------------------------------------------------------------------


@pytest.mark.asyncio
async def test_disallowed_origin_gets_no_cors_header(
    hardened_server: str,
) -> None:
    """A non-allow-listed Origin must not receive access-control-allow-origin."""
    async with httpx.AsyncClient(timeout=httpx.Timeout(10.0)) as client:
        resp = await client.get(
            f"{_api_base(hardened_server)}/health",
            headers={"Origin": DISALLOWED_ORIGIN},
        )
    assert resp.status_code != 401
    assert "access-control-allow-origin" not in {k.lower() for k in resp.headers}


@pytest.mark.asyncio
async def test_allowed_origin_gets_cors_header(hardened_server: str) -> None:
    """The allow-listed Origin must receive access-control-allow-origin."""
    async with httpx.AsyncClient(timeout=httpx.Timeout(10.0)) as client:
        resp = await client.get(
            f"{_api_base(hardened_server)}/health",
            headers={"Origin": ALLOWED_ORIGIN},
        )
    assert resp.status_code != 401
    assert resp.headers.get("access-control-allow-origin") is not None
