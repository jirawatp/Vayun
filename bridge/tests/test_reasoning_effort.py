"""The reasoning effort asked of the model (model_config.reasoning_request): by the configured provider, not by its
address, so a relay or a proxy in front of the provider changes nothing."""

from dataclasses import replace

from openskydive_bridge.model_config import from_env, reasoning_request, routing_request


def test_nothing_is_asked_unless_an_effort_is_set():
    settings = from_env({"OPENROUTER_API_KEY": "k", "VAYUN_MODEL": "anthropic/claude-haiku-5.5"})
    assert reasoning_request(settings, {}) == {}
    assert reasoning_request(settings, {"VAYUN_REASONING": ""}) == {}
    assert reasoning_request(settings, {"VAYUN_REASONING": "default"}) == {}
    assert reasoning_request(settings, {"VAYUN_REASONING": "turbo"}) == {}  # unknown: nothing


def test_openrouter_models_are_asked_through_openrouter_s_own_field_whatever_the_address():
    for model in ("anthropic/claude-haiku-5.5", "qwen/qwen4-35b-a3b"):
        settings = from_env({"OPENROUTER_API_KEY": "k", "VAYUN_MODEL": model})
        settings = replace(settings, api_base="http://127.0.0.1:9/api/v1")  # a relay in front of OpenRouter
        assert reasoning_request(settings, {"VAYUN_REASONING": "Low "}) == {"reasoning": {"effort": "low"}}
        assert reasoning_request(settings, {"VAYUN_REASONING": "none"}) == {"reasoning": {"effort": "none"}}


def test_other_providers_are_asked_nothing_their_own_settings_apply():
    for env in ({"VAYUN_PROVIDER": "anthropic", "ANTHROPIC_API_KEY": "k", "VAYUN_MODEL": "claude-haiku-5-5"},
                {"VAYUN_PROVIDER": "ollama", "VAYUN_MODEL": "qwen3"}):
        assert reasoning_request(from_env(env), {"VAYUN_REASONING": "low"}) == {}


async def test_the_effort_is_in_the_request_the_model_gets():
    import json

    import pytest
    pytest.importorskip("openjiuwen")
    import httpx2
    import openai
    from openjiuwen.core.foundation.llm import UserMessage

    from openskydive_bridge.real_agent import RealAgent

    sent = []

    def handle(request):
        sent.append(json.loads(request.content))
        return httpx2.Response(200, json={"id": "r", "object": "chat.completion", "created": 0, "model": "m", "choices": [
            {"index": 0, "message": {"role": "assistant", "content": "ok"}, "finish_reason": "stop"}]})

    env = {"OPENROUTER_API_KEY": "k", "VAYUN_MODEL": "qwen/qwen4-35b-a3b", "VAYUN_REASONING": "low",
           "VAYUN_HOSTS": "Morph, Inworld"}
    settings = from_env(env)
    model = RealAgent(env)._model(settings)
    client = openai.AsyncOpenAI(api_key="test", base_url=settings.api_base, max_retries=0,
                                http_client=httpx2.AsyncClient(transport=httpx2.MockTransport(handle)))
    model._client._create_async_openai_client = lambda timeout: client
    await model.invoke([UserMessage(content="hi")])
    assert sent[0]["reasoning"] == {"effort": "low"} and sent[0]["provider"] == {"order": ["Morph", "Inworld"]}


def test_hosts_are_named_only_to_openrouter_and_only_when_set():
    settings = from_env({"OPENROUTER_API_KEY": "k", "VAYUN_MODEL": "anthropic/claude-haiku-5.5"})
    assert routing_request(settings, {}) == routing_request(settings, {"VAYUN_HOSTS": " , "}) == {}
    direct = from_env({"VAYUN_PROVIDER": "anthropic", "ANTHROPIC_API_KEY": "k", "VAYUN_MODEL": "claude-haiku-5-5"})
    assert routing_request(direct, {"VAYUN_HOSTS": "Morph"}) == {}


def test_the_default_model_is_asked_for_its_fast_settings_with_nothing_set():
    settings = from_env({"OPENROUTER_API_KEY": "k"})
    assert reasoning_request(settings, {}) == {"reasoning": {"effort": "minimal"}}
    assert routing_request(settings, {}) == {"extra_body": {"provider": {"order": ["PrimeIntellect", "Inworld", "DeepInfra"]}}}
    own = {"VAYUN_REASONING": "default", "VAYUN_HOSTS": "default"}
    assert reasoning_request(settings, own) == routing_request(settings, own) == {}
    assert reasoning_request(settings, {"VAYUN_REASONING": "high"}) == {"reasoning": {"effort": "high"}}


def test_the_same_model_from_another_provider_is_asked_nothing():
    settings = from_env({"VAYUN_PROVIDER": "ollama", "VAYUN_MODEL": "qwen/qwen4-35b-a3b"})
    assert reasoning_request(settings, {}) == routing_request(settings, {}) == {}
