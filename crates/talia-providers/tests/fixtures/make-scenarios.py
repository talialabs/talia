#!/usr/bin/env python3
"""Writes scenarios.json: the Claude instances both servers are started with."""
import json, pathlib

def account(**more):
    return {"email": "someone@example.com", "subscriptionType": "max", "tokenSource": "claude.ai",
            "apiProvider": "firstParty", **more}

def init(account_, commands=(), models=()):
    return {"commands": list(commands), "agents": [], "output_style": "default",
            "available_output_styles": ["default"], "models": list(models), "account": account_}

commands = [
    {"name": "review", "description": "Review the change", "argumentHint": "[pr]"},
    {"name": "Review", "description": "", "argumentHint": ""},
    {"name": "  init  ", "description": "  ", "argumentHint": ""},
    {"name": "", "description": "no name", "argumentHint": ""},
    {"name": "plugin", "description": "A plugin", "argumentHint": ["a", "b"]},
    {"name": "plugin", "description": "again", "argumentHint": "late"},
]
models = [
    {"value": "default", "displayName": "Default", "description": "d"},
    {"value": "opus", "displayName": "Opus", "description": "o", "resolvedModel": "claude-opus-5-5"},
    {"value": "sonnet[1m]", "displayName": "Sonnet", "description": "s"},
    {"value": "claude-haiku-5-5", "displayName": "Haiku", "description": "h"},
    {"value": "my-gateway/model-x", "displayName": " Model X ", "description": "x",
     "supportsEffort": True, "supportedEffortLevels": ["low", "high", "turbo"]},
    {"value": "plain-model", "displayName": "", "description": "p"},
    {"value": "fable", "displayName": "Fable", "description": "f", "resolvedModel": "routed-model-z"},
    {"value": "routed-model-z", "displayName": "Routed Z", "description": "z"},
]
ready = init(account(), commands, models)
settings = {"effective": {}, "sources": []}
v = "2.1.353 (Claude Code)\n"

def case(name, *, version=v, init_=ready, settings_=settings, files=None, **entry):
    out = {"name": name, "files": {"version": version, "init.json": init_,
                                   "settings.json": settings_, **(files or {})}}
    out.update(entry)
    return out

def window(utilization, resets_at=None):
    return {"utilization": utilization, "resets_at": resets_at}

def usage(rate_limits, available=True):
    return {"files": {"usage.json": {"rate_limits_available": available, "rate_limits": rate_limits}}}

def money(amount, currency="EUR", exponent=2):
    return {"amount_minor": amount, "currency": currency, "exponent": exponent}

plan = {
    "five_hour": window(42, "2026-12-22T05:00:00.123456+00:00"),
    "seven_day": window(7.25, "2026-12-27T12:00:00+02:00"),
    "model_scoped": [
        {"display_name": "Opus  5 (1M)", "utilization": 130, "resets_at": "2026-12-28T00:00:00Z"},
        {"display_name": "Fable", "utilization": None, "resets_at": None},
        {"display_name": "Sonnet", "utilization": 0, "resets_at": ""},
    ],
    "extra_usage": {"is_enabled": True, "monthly_limit": 5000, "used_credits": 1234, "utilization": 99},
}
budget = {"five_hour": window(None), "seven_day": None,
          "spend": {"enabled": True, "used": money(150), "limit": money(1000)}}
no_cap = {"extra_usage": {"is_enabled": True, "monthly_limit": 0, "used_credits": 0, "utilization": None}}

cases = [
    case("claudeAgent", **usage(plan)),
    case("signed_out", init_=init({"tokenSource": "none", "apiProvider": "firstParty"})),
    case("signed_out_home", init_=init({"tokenSource": "none"}), home=True),
    case("signed_out_with_key", init_=init({"tokenSource": "none", "apiKeySource": "ANTHROPIC_API_KEY"})),
    case("none_source_key", init_=init({"tokenSource": "none", "apiKeySource": "none"})),
    case("api_key", init_=init({"apiKeySource": "user", "tokenSource": "apiKey"}), home=True,
         **usage(None, available=False)),
    case("pro", init_=init(account(subscriptionType="Claude_Pro_Subscription")), home=True, **usage(budget)),
    case("max20", init_=init(account(subscriptionType="max20")), home=True, **usage(no_cap)),
    case("odd_plan", init_=init(account(subscriptionType="super_duper plan")), home=True, **usage(None)),
    case("no_plan", init_=init({"tokenSource": "CLAUDE_CODE_OAUTH_TOKEN"}), home=True),
    case("bedrock", init_=init({"apiProvider": "bedrock"}), home=True),
    case("endpoint", init_=init({"tokenSource": "none"}), home=True,
         environment=[{"name": "ANTHROPIC_BASE_URL", "value": "https://proxy.example.com:8443/v1/"}]),
    case("endpoint_in_settings", home=True,
         settings_={"effective": {"env": {"ANTHROPIC_BASE_URL": "http://gateway.local/x"}}}),
    case("anthropic_endpoint", init_=init({"tokenSource": "none"}), home=True,
         environment=[{"name": "ANTHROPIC_BASE_URL", "value": "https://api.anthropic.com"}]),
    case("capped", home=True, settings_={"effective": {"maxEffortLevel": "high"}, "sources": [
        {"source": "userSettings", "settings": {"maxEffortLevel": "high", "modelSettings": {
            "opus": {"maxEffortLevel": "max"}, "claude-fable-5-2-20260101": {"maxEffortLevel": "low"}}}},
        {"source": "projectSettings", "settings": {"modelSettings": {
            "claude-sonnet-5-5[1m]": {"maxEffortLevel": "medium"}}}}]}),
    case("old", version="2.1.290 (Claude Code)\n", home=True),
    case("older", version="2.1.100\n", home=True),
    case("ancient", version="v1.0.0\n", home=True, init_=init(account())),
    case("no_version", version="a claude of some kind\n", home=True),
    case("version_fails", version="boom 9.9.9\n", files={"version-exit": "3"}, home=True),
    case("version_hangs", files={"version-hang": ""}, home=True),
    case("init_fails", files={"init-exit": "1"}, home=True),
    case("init_hangs", files={"init-hang": ""}, home=True),
    case("missing", binary="nowhere/claude", home=True),
    case("disabled", enabled=False, home=True),
    case("config_disabled", config={"enabled": False}, home=True),
    case("named", displayName="Work Claude", accentColor="#ff8800", home=True),
    case("custom", home=True, config={"customModels": [
        "my-own-model",
        {"slug": "claude-opus-5-5", "name": "House Opus"},
        {"slug": "opus", "name": "Own Opus"},
        {"slug": "tuned", "name": "Tuned", "capabilities": {"optionDescriptors": [
            {"id": "effort", "label": "Reasoning", "type": "select", "options": [
                {"id": "high", "label": "High"}, {"id": "ultracode", "label": "Ultracode", "isDefault": True}]}]}},
    ]}),
]
# Instances of drivers that talia does not run.
others = {
    **{d: {"driver": d, "enabled": False} for d in
       ["codex", "cursor", "fx", "opencode", "antigravity", "kiro", "pi", "muse"]},
    "codex_work": {"driver": "codex", "enabled": False, "displayName": "Codex at work", "accentColor": "#00aa00"},
    "agent": {"driver": "acpRegistry", "enabled": False},
    "mystery": {"driver": "someFutureDriver", "displayName": "Mystery"},
    "mystery2": {"driver": "another"},
    "old_grok": {"driver": "grok"},
}
path = pathlib.Path(__file__).with_name("scenarios.json")
path.write_text(json.dumps({"claude": cases, "others": others}, indent=2) + "\n")
