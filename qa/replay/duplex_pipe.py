"""QA bridge process. Synthetic row reads only, no hardware or screen access."""
import asyncio
import sys
import os
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[2] / "bridge"))
from duplex_stream import Rows
from openskydive_bridge import realtime_backend, local_words, speech_detect
from openskydive_bridge.live_voice import LiveVoice
from openskydive_bridge.protocol import encode_event
from openskydive_bridge.redact import Redactor
from openskydive_bridge.scope import EveryApp
from openskydive_bridge.server import serve
from openskydive_bridge.session import Session
from openskydive_bridge.stdio import stdin_reader


async def run():
    scrub = Redactor.from_env(os.environ).scrub

    def emit(event):
        print(encode_event(event, scrub), flush=True)

    def build(hands, em):
        language = os.environ.get("VAYUN_QA_QWEN_SCRIPT")
        provider = os.environ.get("VAYUN_LIVE_BACKEND", "gemini")
        if language:
            from qwen_script import ScriptedQwen
            provider = "qwen"
            factory = lambda: ScriptedQwen(language, native=True)
            live = LiveVoice(factory, hands, em)
        else:
            factory = lambda: realtime_backend.create_backend(os.environ)
            live = LiveVoice(factory, hands, em,
                         lambda kind, **fields: print(kind, fields.get("held", ""), file=sys.stderr, flush=True),
                         cap_usd_per_hour=.05,
                         detector_factory=speech_detect.default_detector,
                         spotter=local_words.default_spotter, require_local=True)

        live.providers = {provider: factory}
        return live

    agent = Rows([])
    agent.read = []
    session = Session(agent, emit, scope=EveryApp(), live_voice=build)

    await serve(stdin_reader(), session)


if __name__ == "__main__":
    asyncio.run(run())
