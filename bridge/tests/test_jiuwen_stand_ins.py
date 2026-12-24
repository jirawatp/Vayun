"""Lifecycle and writes of the loopback server shared by the synthetic model tests."""

import http.client
import json
import socket

import pytest

from .jiuwen_stand_ins import ScriptedModel, text_reply


def test_close_releases_the_listening_socket():
    model = ScriptedModel([])
    model.close()
    assert model._server.socket.fileno() == -1


@pytest.mark.parametrize("window, status", [(None, 200), (1, 400)])
def test_a_small_reply_is_submitted_with_its_headers(monkeypatch, window, status):
    # Observe the server's submissions, independent of how the OS splits or coalesces TCP packets.
    submissions = []

    def observe(write):
        def record(sock, data, *args, **kwargs):
            if bytes(data).startswith(b"HTTP/"):
                submissions.append(bytes(data))
            return write(sock, data, *args, **kwargs)
        return record

    monkeypatch.setattr(socket.socket, "sendall", observe(socket.socket.sendall))
    monkeypatch.setattr(socket.socket, "send", observe(socket.socket.send))
    model = ScriptedModel([text_reply("Done.")], window=window)
    client = http.client.HTTPConnection("127.0.0.1", model._server.server_port, timeout=5)
    try:
        client.request("POST", "/v1/chat/completions", body=b"{}")
        reply = client.getresponse()
        body = reply.read()
        assert reply.status == status and json.loads(body)
        assert len(submissions) == 1
        assert submissions[0].partition(b"\r\n\r\n")[2] == body
    finally:
        client.close()
        model.close()
