#!/usr/bin/env python3
"""Writes `oauth-scenarios.json`, what `TaliaMcpOAuth.test.ts` (upstream) and
`oauth/tests.rs` (talia) both play against a fake OAuth server.

`BASE` is the fake server's address, `OTHER` the same server under the name
`localhost`, which is another origin, and `PADDING` 300,000 bytes."""

import json
import pathlib

SERVER = {"name": "logs"}


def metadata(base="BASE", issuer="BASE", **extra):
    document = {
        "issuer": issuer,
        "authorization_endpoint": f"{base}/authorize",
        "token_endpoint": f"{base}/token",
        "registration_endpoint": f"{base}/register",
    }
    document.update(extra)
    return {key: value for key, value in document.items() if value is not None}


def fake(**changes):
    served = {
        "documents": {
            "/.well-known/oauth-protected-resource/mcp": {
                "resource": "BASE/mcp",
                "authorization_servers": ["BASE"],
            },
            "/.well-known/oauth-authorization-server": metadata(),
        },
        "challenge": None,
        "register": {"status": 201, "body": {"client_id": "registered"}},
        "authorization_code": {
            "status": 200,
            "body": {"access_token": "first", "expires_in": 60, "refresh_token": "r"},
        },
        "refresh_token": {"status": 200, "body": {"access_token": "second", "expires_in": 3600}},
    }
    served.update(changes)
    return served


def resource(issuer="BASE", **extra):
    document = {"resource": "BASE/mcp", "authorization_servers": [issuer]}
    document.update(extra)
    return document


def scenario(name, steps, server=None, **changes):
    return {"name": name, "server": server or SERVER, "fake": fake(**changes), "steps": steps}


def confidential(client_id="mine", secret="client-secret", **oauth):
    client = {"clientId": client_id}
    if secret is not None:
        client["clientSecret"] = secret
    client.update(oauth)
    return {"name": "mail", "oauth": client}


SIGN_IN = ["start", {"complete": "approved"}]
long_lived = {"status": 200, "body": {"access_token": "first", "expires_in": 3600, "refresh_token": "r"}}

scenarios = [
    scenario(
        "a sign-in, its token and its refresh",
        [
            "status", "holdsToken", "start",
            {"complete": "REDIRECT?code=c&state=x"},
            {"complete": "http://127.0.0.1:1/?code=c&state=STATE"},
            {"complete": "not an address at all"},
            {"complete": "approved"},
            "status", "holdsToken", "accessToken", "accessToken",
            {"complete": "approved"},
            {"url": "BASE/mcp/elsewhere"}, "accessToken", "holdsToken",
            {"url": "BASE/mcp"}, "accessToken", "signOut", "accessToken", "holdsToken",
        ],
    ),
    scenario(
        "an address pasted without its scheme, declined, or without a code",
        [
            "start",
            {"complete": "REDIRECT?error=access_denied&state=STATE"},
            {"complete": "REDIRECT?error=server_error&state=STATE"},
            {"complete": "  BARE_REDIRECT?code=c&state=STATE  "},
            "accessToken",
        ],
    ),
    scenario("a token endpoint over plain HTTP off this machine", ["start", "status"], documents={
        "/.well-known/oauth-protected-resource/mcp": resource(),
        "/.well-known/oauth-authorization-server": metadata(
            token_endpoint="http://attacker.example/token",
        ),
    }),
    scenario(
        "a configured secret goes only to a sign-in server settings trust",
        [
            "start",
            {"server": confidential(issuer="https://accounts.example")}, "start",
            {"server": confidential(issuer="OTHER")}, "start", {"complete": "approved"}, "accessToken",
            {"server": confidential(issuer="OTHER", secret=None, client_id="theirs")}, "accessToken",
            {"server": {"name": "mail"}}, "accessToken",
        ],
        server=confidential(),
        documents={
            "/.well-known/oauth-protected-resource/mcp": resource("OTHER"),
            "/.well-known/oauth-authorization-server": metadata("OTHER", "OTHER"),
        },
    ),
    scenario("metadata that names another issuer", ["start", "status"], documents={
        "/.well-known/oauth-protected-resource/mcp": resource(),
        "/.well-known/oauth-authorization-server": metadata(issuer="https://someone.else"),
    }),
    scenario("a resource document of another resource", ["start"], documents={
        "/.well-known/oauth-protected-resource/mcp": {"resource": "BASE/other"},
        "/.well-known/oauth-authorization-server": metadata(),
    }),
    scenario(
        "a client that takes Basic only",
        [*SIGN_IN, "accessToken", {"server": confidential("changed", "a b&c", )}, "accessToken"],
        server=confidential("mine id", "s:e c/r+t"),
        documents={
            "/.well-known/oauth-protected-resource/mcp": resource(),
            "/.well-known/oauth-authorization-server": metadata(
                token_endpoint_auth_methods_supported=["client_secret_basic"],
            ),
        },
    ),
    scenario("a confidential client when the server lists no method", SIGN_IN, server=confidential()),
    scenario(
        "a confidential client when the server takes the secret in the form",
        [*SIGN_IN, "accessToken"],
        server=confidential(),
        documents={
            "/.well-known/oauth-protected-resource/mcp": resource(),
            "/.well-known/oauth-authorization-server": metadata(
                token_endpoint_auth_methods_supported=["client_secret_basic", "client_secret_post"],
            ),
        },
    ),
    scenario(
        "a secret the server issued at registration",
        [*SIGN_IN, "accessToken"],
        register={"status": 201, "body": {"client_id": "made", "client_secret": "issued"}},
    ),
    scenario("a registration that gives no client", ["start"], register={"status": 400, "body": {"error": "no"}}),
    scenario("a server with no registration", ["start", {"server": {"name": "logs", "oauth": {"clientId": "mine"}}}, "start", {"complete": "approved"}, "accessToken"], documents={
        "/.well-known/oauth-protected-resource/mcp": resource(),
        "/.well-known/oauth-authorization-server": metadata(registration_endpoint=None),
    }),
    scenario(
        "only standard error codes are shown",
        ["start", {"complete": "approved"}, {"fake": {"authorization_code": {"status": 400, "body": {"error": "invalid_client"}}}}, {"complete": "approved"},
         {"fake": {"authorization_code": {"status": 400, "body": {"error": "invalid_grant", "error_description": "the code c"}}}}, {"complete": "approved"},
         {"fake": {"authorization_code": {"status": 200, "body": {"token": "none"}}}}, {"complete": "approved"}],
        authorization_code={"status": 400, "body": {"error": "leak-the-code-c"}},
    ),
    scenario(
        "a token endpoint off the issuer's origin",
        ["start",
         {"server": confidential(tokenEndpoint="OTHER/token/")}, "start",
         {"server": confidential(tokenEndpoint="OTHER/token")}, "start", {"complete": "approved"}, "accessToken",
         {"server": confidential()}, "accessToken"],
        server=confidential(),
        documents={
            "/.well-known/oauth-protected-resource/mcp": resource(),
            "/.well-known/oauth-authorization-server": metadata(token_endpoint="OTHER/token"),
        },
    ),
    scenario(
        "an outage keeps a grant and a refusal forgets it",
        [*SIGN_IN,
         {"fake": {"refresh_token": {"status": 503, "body": {}}}}, "accessToken", "holdsToken",
         {"accessToken": "first"}, "holdsToken",
         {"fake": {"refresh_token": {"status": 400, "body": {"error": "invalid_grant"}}}}, "accessToken",
         {"accessToken": "first"}, "holdsToken"],
    ),
    scenario(
        "a refresh that gives a new refresh token",
        [*SIGN_IN, "accessToken", {"accessToken": "second"}],
        refresh_token={"status": 200, "body": {"access_token": "second", "expires_in": 3600, "refresh_token": "r2"}},
    ),
    scenario(
        "a token without a refresh token",
        [*SIGN_IN, "holdsToken", "accessToken", {"accessToken": "first"}, "accessToken", "holdsToken"],
        authorization_code={"status": 200, "body": {"access_token": "first", "expires_in": 60}},
    ),
    scenario(
        "a token the server turns down early",
        [*SIGN_IN, "accessToken", {"accessToken": "first"}, {"accessToken": "first"}],
        authorization_code=long_lived,
    ),
    scenario("metadata under an issuer's path", ["start"], documents={
        "/.well-known/oauth-protected-resource/mcp": resource("BASE/tenant"),
        "/tenant/.well-known/openid-configuration": metadata(issuer="BASE/tenant"),
    }),
    scenario("metadata in a sign-in challenge", ["start"], documents={
        "/prm": resource(scopes_supported=["read", "write", 3]),
        "/.well-known/oauth-authorization-server": metadata(),
    }, challenge='Bearer resource_metadata="BASE/prm"'),
    scenario("a challenge that names another origin", ["start"], documents={
        "/prm": resource(),
    }, challenge='Bearer resource_metadata="OTHER/prm"'),
    scenario("a server that takes no OAuth", ["status", "start"], documents={}),
    scenario("metadata past its size limit", ["start"], documents={
        "/.well-known/oauth-authorization-server": metadata(padding="PADDING"),
    }),
]

path = pathlib.Path(__file__).with_name("oauth-scenarios.json")
path.write_text(json.dumps(scenarios, indent=1) + "\n")
print(len(scenarios), "scenarios")
