"""Offline reference for bench_region_reader.rs using production ScreenStream.latest.

Run once in an isolated Python process under the Windows test job. All
pixels and counters are synthetic. Never launch a helper or request a read.
"""

import json
import mmap
from pathlib import Path
import struct
import sys
from time import perf_counter_ns


def offline(event, args):
    if event.startswith(("socket.", "subprocess.", "os.exec", "os.spawn")) or event == "os.system":
        raise RuntimeError("unexpected external operation")


def measure(width, height):
    from openskydive_bridge.screen_stream import ScreenStream

    size = width * height * 4
    stride = (size + 16383) // 16384 * 16384
    data = mmap.mmap(-1, 16384 + stride * 3)
    rect = (16, 32, width, height)
    struct.pack_into("<8I2Q6d2Q3I", data, 0, 0x5353534F, 2, width, height, width * 4, 0x42475241, 3, 0,
                     16384, stride, *rect, 1, 1, 5, 7, 24, 41, 0)
    struct.pack_into("<Q4dQQ", data, 128, 8, *rect, 1, 970_000_000)
    struct.pack_into("<6Q4dQ", data, 608, 4, 5, 960_000_000, 990_000_000, 980_000_000, 960_000_000, *rect, 1)
    start = 16384 + stride
    fill = bytes([17]) * 4096
    for offset in range(0, size, 4096):
        block = fill[:size - offset]
        data[start + offset:start + offset + len(block)] = block
    stream = ScreenStream(region=rect, window_id=41, helper="unused")
    stream._mm = data
    stream._map_header()
    samples = []
    for i in range(101):
        seq, capture = 5 + 3 * i, 960_000_000 + i
        struct.pack_into("<2Q", data, 96, seq, seq + 2)
        struct.pack_into("<3Q", data, 608, 4 + 2 * i, seq, capture)
        struct.pack_into("<Q", data, 648, capture)
        begin = perf_counter_ns()
        frame = stream.latest()
        samples.append(perf_counter_ns() - begin)
        if (frame.seq, frame.capture_ns, len(frame.pixels), frame.pixels[0], frame.pixels[-1]) != (
                seq, capture, size, 17, 17):
            raise RuntimeError("unexpected frame")
        del frame
    data.close()
    print("REGION", width, height, json.dumps(samples))


if __name__ == "__main__":
    sys.addaudithook(offline)
    sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "bridge"))
    measure(640, 360)
    measure(1280, 720)
