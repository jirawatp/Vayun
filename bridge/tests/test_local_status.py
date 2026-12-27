import pytest

from openskydive_bridge import local_status
from openskydive_bridge.local_status import status, stream_effect, watch_unavailable, without_paths
from openskydive_bridge.locate_model import Unavailable

READABLE = lambda: 5.0  # noqa: E731 - the desktop's idle time, readable
DEFAULT = {}  # the jiuwen agent is the default
CLASSIC = {"VAYUN_AGENT": "classic"}
BACKEND = object()  # a backend that is there (not loaded: status never loads it)
GUIDE = "https://github.com/jirawatp/Vayun/blob/vayun/preview/docs/local-model.md"


def test_no_backend_says_why_without_the_user() -> None:
    missing = Unavailable("the model's files are not on this machine (missing model.safetensors in "
                          "/Users/someone/.cache/huggingface/hub/models--x/snapshots/8f87); download them as "
                          f"docs/local-model.md says: {GUIDE}")
    found = status(DEFAULT, "darwin", backend=missing)
    assert found == {"agent": True, "locate": False, "watch_and_click": False, "stream": None,
                     "reason": "the model's files are not on this machine (missing model.safetensors in "
                               "~/.cache/huggingface/hub/models--x/snapshots/8f87); download them as "
                               f"docs/local-model.md says: {GUIDE}"}


def test_everything_there_offers_both_tools() -> None:
    assert status(DEFAULT, "darwin", backend=BACKEND, idle=READABLE, stream=None) == {
        "agent": True, "locate": True, "watch_and_click": True, "reason": None, "stream": None}


def test_the_classic_agent_comes_first_even_when_both_tools_could_be_offered() -> None:
    found = status(CLASSIC, "darwin", backend=BACKEND, idle=READABLE, stream=None)
    assert (found["agent"], found["locate"], found["watch_and_click"]) == (False, True, True)
    assert found["reason"] == local_status.CLASSIC_CHOSEN
    missing = status(CLASSIC, "darwin", backend=Unavailable("no local model backend"))
    assert missing["reason"] == local_status.CLASSIC_CHOSEN


def test_a_misspelt_agent_is_named_as_the_bridge_names_it() -> None:
    found = status({"VAYUN_AGENT": "jiuwn"}, "darwin", backend=BACKEND, idle=READABLE, stream=None)
    assert found["agent"] is False
    assert found["reason"].startswith("VAYUN_AGENT='jiuwn' is not an agent")


def test_without_the_screen_stream_windows_reads_every_cycle_and_linux_has_no_area_mode() -> None:
    why = r"the screen stream helper is not built (C:\Users\John Smith\osk\screen-stream-win\helper.exe)"
    found = status(DEFAULT, "win32", backend=BACKEND, idle=READABLE, stream=why)
    assert found["watch_and_click"] is True
    assert found["stream"] == (r"the area mode reads the window every cycle, more slowly: "
                               r"the screen stream helper is not built (~\osk\screen-stream-win\helper.exe)")
    assert stream_effect("linux", "no X11").startswith("the area mode (region) does not run: ")


@pytest.mark.parametrize("recognizes", [False, None])
def test_linux_without_text_recognition_offers_locate_only(monkeypatch, recognizes) -> None:
    from openskydive_bridge import screen_text

    monkeypatch.setattr(screen_text, "unavailable", lambda system=None: "RapidOCR is not installed")
    found = status(DEFAULT, "linux", backend=BACKEND, recognizes=recognizes, idle=READABLE, stream=None)
    assert (found["locate"], found["watch_and_click"]) == (True, False)
    assert found["reason"] == "the driver has no text recognition here, and RapidOCR is not installed"


def test_the_cpu_and_an_unreadable_idle_time_are_the_reasons_local_tools_gives() -> None:
    assert watch_unavailable({"VAYUN_LOCATE_DEVICE": "cpu"}, "darwin", True, READABLE) == local_status.ON_CPU
    assert watch_unavailable({}, "darwin", True, None) == local_status.NO_IDLE
    assert watch_unavailable({}, "win32", False, READABLE) is None  # the driver reads the text there


def test_a_users_folder_becomes_home_whatever_its_spaces_and_slashes() -> None:
    nowhere = "/nobody"
    assert without_paths(r"in C:\Users\John Smith\.cache\x now", nowhere) == r"in ~\.cache\x now"
    assert without_paths("in C:/Users/john/x now", nowhere) == "in ~/x now"
    assert without_paths("in /home/john doe/.cache/x now", nowhere) == "in ~/.cache/x now"
    assert without_paths("(/Users/someone)", nowhere) == "(~)"
    assert without_paths(r"in D:\Data\me\x and E:\data\me\y", r"D:\Data\me") == r"in ~\x and …\y"
    assert without_paths("in /srv/me/x", "/srv/me") == "in ~/x"


def test_a_users_folder_with_a_comma_an_apostrophe_or_brackets_in_its_name_is_left_out_whole() -> None:
    nowhere = "/nobody"
    assert without_paths("/Users/o'brien/x/model.bin missing", nowhere) == "~/x/model.bin missing"
    assert without_paths("in /home/smith, john/.cache/x now", nowhere) == "in ~/.cache/x now"
    assert without_paths(r"in C:\Users\Ann (Work)\x\m.bin now", nowhere) == r"in ~\x\m.bin now"
    # With no slash after it, the name runs to a bracket, a semicolon or the line's end: the rest may go with it.
    assert without_paths("in /home/o'brien now", nowhere) == "in ~"
    assert without_paths("in /Users/a,b now", nowhere) == "in ~"
    assert without_paths("in /Users/Ann Smith now", nowhere) == "in ~"
    assert without_paths(r"in C:\Users\Ann Smith now", nowhere) == "in ~"
    assert without_paths("see /home/Mary Jo Lee.", nowhere) == "see ~."
    assert without_paths("(/Users/someone), then", nowhere) == "(~), then"


@pytest.mark.parametrize("said, left", [
    ("open file:///Users/alice/Documents/secret.txt now", "open file://~/Documents/secret.txt now"),
    ("open file:///home/alice/doc.txt now", "open file://~/doc.txt now"),
    ("cfg:/Users/alice/x", "cfg:~/x"),
    ("cc -I/home/alice/include x", "cc -I~/include x"),
    ("at ~/Users/alice/x", "at ~~/x"),
])
def test_a_users_folder_after_a_scheme_with_no_host_a_colon_or_a_flag_is_still_left_out(said, left) -> None:
    for home in ("/Users/alice", "/nobody"):
        assert without_paths(said, home) == left
        assert "alice" not in without_paths(said, home)


@pytest.mark.parametrize("said", [
    r"C:\Users\Ann Smith and C:\Users\Bob Lee", r"in C:\Users\Ann Smith now and D:\Users\Bob Lee\x",
    r"C:\Users\Ann Smith; C:\Users\Bob Lee\x", r"(C:\Users\Ann Smith\x) and (C:\Users\Bob Lee\y)",
    r"\\srv\Users\Bob Lee\x",
])
def test_a_second_users_folder_on_the_line_is_left_out_too(said) -> None:
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), without_paths(said, r"C:\Users\Ann Smith"), _no_paths(said)):
        assert "Bob" not in left and "Lee" not in left and "Ann" not in left and "Smith" not in left, (said, left)


@pytest.mark.parametrize("said", [
    r"\\Alice-PC\Users\Bob Lee", r"cannot open \\Alice-PC\Users\Bob Lee now", r"\\Alice-PC\Users\Bob",
    r"\\Alice-PC\Users\Bob Lee\notes.txt", r"\\Alice-PC/Users/Bob Lee", r"\\Alice-PC\Users\Bob Lee and \\Carol-PC\Users\Dan",
    # "Users" further in: an administrative share, a long UNC path, a share's own folder, an IP address for the host.
    r"\\Alice-PC\c$\Users\Bob Lee", r"\\?\UNC\Alice-PC\Users\Bob Lee", r"\\Alice-PC\share\sub\Users\Bob Lee",
    r"\\10.0.0.5\Users\Bob Lee", r"\\10.0.0.5\c$\Users\Bob Lee\notes.txt",
    # Then quotes or punctuation.
    r'open "\\Alice-PC\c$\Users\Bob Lee" now', r"(\\Alice-PC\c$\Users\Bob Lee).", r"at \\Alice-PC\c$\Users\Bob Lee, then",
    r"'\\Alice-PC\c$\Users\Bob Lee'",
])
def test_a_users_folder_on_a_unc_share_leaves_out_the_host_and_the_name(said) -> None:
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), _no_paths(said)):
        for word in ("Alice", "Bob", "Lee", "Carol", "Dan"):
            assert word not in left, (said, left)


@pytest.mark.parametrize("said", [
    r"\\srv\Users\Ann Smith\OneDrive - Ann Smith\private.txt", r"\\srv\c$\Users\Ann Smith\Projects\ann smith\x.txt",
    r"\\srv\Users\Ann Smith\My Files\Ann Smith 2024\x.txt", r"C:\Users\Ann Smith\OneDrive - Ann Smith\x",
    r"open C:\Users\Ann Smith\OneDrive - Ann Smith\x.txt now", "/home/ann/ann-notes/x.txt",
    "/Users/Ann Smith/Ann Smith Docs/x.pdf", r"C:\Users\Ann Smith\x.txt and D:\Backup\Ann Smith\y.txt",
])
def test_a_users_name_again_further_along_the_path_or_line_is_left_out_too(said) -> None:
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), without_paths(said, r"C:\Users\Ann Smith"), _no_paths(said)):
        assert "ann" not in left.lower() and "smith" not in left.lower(), (said, left)


@pytest.mark.parametrize(("said", "kept"), [
    (r"/home/c/x; C:\Windows\System32\drivers\etc\hosts", "Windows"),
    (r"/home/d/x failed; also D:\ProgramData\secret dir\y.log", "ProgramData"),
])
def test_a_one_letter_user_name_leaves_a_drive_path_to_its_own_rule(said, kept) -> None:
    # The name "c" is not a drive letter: "C:\..." further on is still a path, and its folders go.
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), _no_paths(said)):
        assert kept not in left and "~:" not in left, (said, left)


@pytest.mark.parametrize("said", [
    "file:///Users/Ann Smith/OneDrive - Ann Smith/x.txt", "smb://srv/home/Ann Smith/Ann Smith Docs/x",
    r"see https://h/x;C:\Users\Ann Smith\Ann Smith-secret\y", r"copy C:\Users\Ann Smith to D:\Backup\Ann Smith\2024",
])
def test_a_name_in_a_url_or_before_another_path_is_left_out_again_further_on(said) -> None:
    # Better too much left out than a name let through: every user folder's name counts, in a URL or not.
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), _no_paths(said)):
        assert "ann" not in left.lower() and "smith" not in left.lower(), (said, left)


@pytest.mark.parametrize("said", [
    "see https://h/" * 7000 + "x /home/ann/y",
    r"\\a\b c" * 15000,
    r"C:\Users\a b c " * 7000,
    "/home/ann/x " * 9000,
    "https://h/Users/ann/" * 5000,
])
def test_a_long_text_is_scrubbed_in_well_under_a_second(said) -> None:
    import time

    from openskydive_bridge.watch_area import _no_paths

    assert len(said) >= 64_000
    for scrub in (lambda text: without_paths(text, "/nobody"), _no_paths):
        began = time.monotonic()
        scrub(said[:100_000])
        assert time.monotonic() - began < 1.0, said[:40]


def test_this_machines_home_name_again_further_along_is_left_out_too() -> None:
    left = without_paths(r"C:\Users\Ann Smith\OneDrive - Ann Smith\x.txt", r"C:\Users\Ann Smith")
    assert "Ann" not in left and "Smith" not in left, left
    assert "ann" not in without_paths("see /srv/ann-data/x, then /home/ann/y", "/home/ann")


@pytest.mark.parametrize("said", [
    r"cannot open \Users\Bob Lee\notes.txt", r"\Users\Bob Lee", r'open "\Users\Bob Lee" now', r"(\Users\Bob Lee)",
])
def test_a_users_folder_with_no_drive_leaves_out_the_name(said) -> None:
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), _no_paths(said)):
        assert "Bob" not in left and "Lee" not in left, (said, left)


@pytest.mark.parametrize("said", [
    "see https://h/x,/home/alice/secret now", r"see https://h/x;C:\Users\alice\secret now",
    "see https://h/x(/home/alice/secret) now", "see https://h/x|/home/alice/s now",
    "open file://localhost/Users/alice/secret.txt", "open file://host/home/alice/secret.txt", "C://Users/alice/x",
    "see https://example.com/home/alice/page now", "a https://a/b /home/alice/c https://d/e /Users/alice/f",
])
def test_a_users_folder_next_to_or_inside_a_url_is_left_out_too(said) -> None:
    # A URL's own "/home/…" or "/Users/…" goes as well: the URL is harder to read, and no name gets through.
    for home in ("/Users/alice", "/nobody"):
        assert "alice" not in without_paths(said, home), said


def test_other_folders_keep_their_last_part_and_urls_stay() -> None:
    nowhere = "/nobody"
    assert without_paths("in /usr/lib/Vayun/bridge/runtime/bin/python3 now", nowhere) == "in …/python3 now"
    assert without_paths(r"at C:\Program Files\Vayun\bridge", nowhere) == r"at …\bridge"
    assert without_paths(r"on \\server\share\John\x.txt now", nowhere) == r"on …\x.txt now"
    assert without_paths(f"see {GUIDE}", nowhere) == f"see {GUIDE}"
    assert without_paths("on darwin/arm64", nowhere) == "on darwin/arm64"
    assert without_paths("in ~/.cache/vayun/locate", nowhere) == "in ~/.cache/vayun/locate"


@pytest.mark.parametrize("said", [
    "/Users/张三/x.txt 是张三的文件", "张三的文档在 /home/张三/文档/a.txt", r"C:\Users\王小明\桌面\a.txt（王小明）",
    r"C:\Users\王小明\a.txt 和 D:\备份\王小明的照片\b.jpg", "/Users/张三/x 请发给张三丰",
])
def test_a_chinese_name_is_left_out_again_with_no_space_around_it(said) -> None:
    # Chinese is written without spaces between words: the name shows again inside a run of other characters.
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), _no_paths(said, "/nobody")):
        assert "张三" not in left and "王小明" not in left, (said, left)


@pytest.mark.parametrize(("said", "gone"), [
    ("/home/Ann Smith/x.txt, sent by AnnSmith", "annsmith"), (r"C:\Users\zhang.san\x and zhangsan@mail", "zhangsan"),
    (r"C:\Users\ann_smith\x; annsmith", "annsmith"), ("/Users/ann-marie/x then annmarie", "annmarie"),
])
def test_a_names_words_written_run_together_are_left_out_too(said, gone) -> None:
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), _no_paths(said, "/nobody")):
        assert gone not in left.lower(), (said, left)


@pytest.mark.parametrize(("home", "said"), [
    ("/var/lib/ann", "/var/lib/ann/x; the owner is ann"), ("/data/staff/ann/", "see /data/staff/ann/x and ann again"),
    (r"D:\Profiles\ann", r"D:\Profiles\ann\x and ann"), (r"\\srv\profiles$\ann", r"\\srv\profiles$\ann\x for ann"),
    ("/var/lib/张三", "/var/lib/张三/x 张三的"),
])
def test_this_machines_home_outside_the_usual_folders_leaves_its_name_out_too(home, said) -> None:
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, home), _no_paths(said, home)):
        assert "ann" not in left.lower() and "张三" not in left, (home, said, left)


@pytest.mark.parametrize("home", ["/", "C:\\", "", "/home/c"])
def test_a_home_with_no_name_or_a_drive_letter_for_one_leaves_drive_paths_to_their_rule(home) -> None:
    from openskydive_bridge.watch_area import _no_paths

    said = r"/srv/x and C:\Windows\System32\drivers\etc\hosts"
    for left in (without_paths(said, home), _no_paths(said, home)):
        assert "Windows" not in left and "~:" not in left and "srv" not in left, (home, left)


@pytest.mark.parametrize("said", ["cd ~ann/projects now", "'~ann/x'", r"~ann\x here", "~张三/文档", "(~ann/x)"])
def test_a_users_home_written_with_a_tilde_and_their_name_leaves_the_name_out_of_the_path(said) -> None:
    # The name is left out of the path only: "~half/full" and "~ms/frame" are written the same way, so a word
    # after "~" is never taken out all over the text.
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), _no_paths(said, "/nobody")):
        assert "ann" not in left.lower() and "张三" not in left, (said, left)


@pytest.mark.parametrize(("said", "kept"), [
    ("took ~half/full time; half done", "half done"), ("rate ~ms/frame, 12 ms", "12 ms"),
    (r"C:\Temp\~tmp\a.bin failed; tmp is full", "tmp is full"), ("/x/~cache/y; the cache is cold", "the cache is cold"),
])
def test_a_word_after_a_tilde_is_not_taken_out_elsewhere(said, kept) -> None:
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), _no_paths(said, "/nobody")):
        assert kept in left, (said, left)


@pytest.mark.parametrize("said", [".~a" * 20000, "=~ab" * 20000, "~" + "a" * 60000, " ~a.b" * 12000])
def test_a_long_run_of_tildes_is_scrubbed_in_well_under_a_second(said) -> None:
    import time

    from openskydive_bridge.watch_area import _no_paths

    for scrub in (lambda text: without_paths(text, "/nobody"), lambda text: _no_paths(text, "/nobody")):
        began = time.monotonic()
        scrub(said)
        assert time.monotonic() - began < 1.0, said[:20]


@pytest.mark.parametrize(("home", "said"), [
    ("/var/lib/vayun", f"see {GUIDE}; set VAYUN_AGENT=classic"), ("/srv/agent", "the agent and the model"),
    ("/root", "the root cause"), ("/data", "the app data"), (r"D:\agent", "the agent and the model"),
])
def test_a_home_outside_the_usual_folders_takes_no_word_unless_the_home_itself_is_in_the_text(home, said) -> None:
    from openskydive_bridge.watch_area import _no_paths

    assert _no_paths(said, home) == _no_paths(said, "/nobody") and without_paths(said, home) == without_paths(said, "/nobody")


@pytest.mark.parametrize("home", ["/var/lib/vayun", "/srv/agent", "/root", "/data"])
def test_this_files_cases_hold_whatever_this_machines_home_is(home, monkeypatch) -> None:
    # _no_paths and status take this machine's home when given none: the cases above must not depend on it.
    monkeypatch.setenv("HOME", home)
    monkeypatch.setenv("USERPROFILE", home)
    test_the_classic_agent_comes_first_even_when_both_tools_could_be_offered()
    test_a_misspelt_agent_is_named_as_the_bridge_names_it()
    from openskydive_bridge.watch_area import _no_paths

    for said in (f"see {GUIDE}", "VAYUN_AGENT=classic", "the agent and the model", "root cause", "app data"):
        assert _no_paths(said) == _no_paths(said, "/nobody") and without_paths(said) == without_paths(said, "/nobody"), (home, said)


@pytest.mark.parametrize(("said", "names"), [
    ("/Users/ann/x 是ann的文件", ["ann"]), ("/home/zhangsan/x zhangsan的文件", ["zhangsan"]),
    (r"C:\Users\Ann Smith\x 请发给AnnSmith谢谢", ["ann", "smith"]), ("/Users/张San/x and 张san", ["张san"]),
    ("/Users/ann/x and ＡＮＮ", ["ann", "ａｎｎ"]), ("/Users/Ａｎｎ/x and Ann", ["ann", "ａｎｎ"]), ("/Users/Jose\u0301/x and Jose\u0301", ["josé", "jose\u0301"]),
    ("/Users/김철수/x 김철수의 파일", ["김철수"]), ("/home/สมชาย/x ของสมชายครับ", ["สมชาย"]),
    ("/Users/ﾔﾏﾀﾞ/x ﾔﾏﾀﾞさん", ["ﾔﾏﾀﾞ"]),
])
def test_a_name_glued_to_other_scripts_or_written_another_way_is_left_out(said, names) -> None:
    import unicodedata

    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), _no_paths(said, "/nobody")):
        folded = unicodedata.normalize("NFC", left).lower()
        assert not any(unicodedata.normalize("NFC", name) in folded for name in names), (said, left)


@pytest.mark.parametrize("said", ["about ~2 GB at ~/x", "~/.cache/x is ~5 MB", "use ~ for home, ~200/s"])
def test_a_tilde_before_a_number_or_alone_takes_no_name(said) -> None:
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), _no_paths(said, "/nobody")):
        for word in ("GB", "MB", "home", "about", "use"):
            assert (word in left) == (word in said), (said, left)


def test_missing_initials_do_not_build_an_alternation_of_every_user(monkeypatch):
    import re

    from openskydive_bridge.watch_area import without_user_folders

    escaped = []
    escape = re.escape

    def record(word):
        escaped.append(word)
        return escape(word)

    names = [f"u{n}x" for n in range(1000)]
    with monkeypatch.context() as patch:
        patch.setattr(re, "escape", record)
        assert without_user_folders("file missing", names) == "file missing"
    assert not set(names).intersection(escaped)


def test_user_initials_match_with_the_same_unicode_case_and_punctuation_rules():
    from openskydive_bridge.watch_area import without_user_folders

    names = ["sample", "info", "]42", "^32", "-27", "x"]
    text = "ſample İNFO ıNFO ]42 ^32 -27 ของSampleครับ X:/drive examples"
    assert without_user_folders(text, names) == "~ ~ ~ ~ ~ ~ ของ~ครับ X:/drive examples"


@pytest.mark.parametrize(("said", "gone"), [
    (" ".join(f"/home/u{n:04d}x{chr(97 + n % 26)}/f 张{n % 50}三" for n in range(3000)), "u0042x"),
    (" ".join(f"/home/{chr(0x4E00 + n)}{chr(0x5000 + n)}/f 是{chr(0x4E00 + n)}{chr(0x5000 + n)}的" for n in range(4000)),
     chr(0x4E00 + 42) + chr(0x5000 + 42)),
])
def test_many_different_user_names_in_a_long_text_are_scrubbed_in_well_under_a_second(said, gone) -> None:
    import time

    from openskydive_bridge.watch_area import _no_paths

    said = said[:100_000]
    for scrub in (lambda text: without_paths(text, "/nobody"), lambda text: _no_paths(text, "/nobody")):
        began = time.monotonic()
        left = scrub(said)
        assert time.monotonic() - began < 1.0
        assert gone not in left


@pytest.mark.parametrize(("home", "said"), [
    ("/Users/ann/Library/Containers/com.x.app/Data", "no data for ann"), ("/Users/ann/Documents", "the owner is ann"),
    (r"C:\Users\ann\AppData\Roaming", "the owner is ann"), ("/home/ann/.local/share", "the owner is ann"),
])
def test_a_home_inside_a_users_folder_gives_that_users_name_not_its_last_folder(home, said) -> None:
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, home), _no_paths(said, home)):
        assert "ann" not in left and left.startswith(said.split(" ann")[0].split()[0]), (home, left)
    assert "data" in without_paths("no data for ann", "/Users/ann/Library/Containers/com.x.app/Data")


@pytest.mark.parametrize(("home", "said", "kept"), [
    ("/data", "/database/x and data", "and data"), ("/root", "/rootfs/x; the root cause", "the root cause"),
    ("/data", "/srv/data/x and app data", "app data"),
])
def test_a_home_outside_the_usual_folders_counts_only_as_a_whole_path(home, said, kept) -> None:
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, home), _no_paths(said, home)):
        assert kept in left, (home, said, left)


@pytest.mark.parametrize(("home", "said"), [
    ("D:/Profiles/ann", r"D:\Profiles\ann\x for ann"), (r"D:\Profiles\ann", "D:/Profiles/ann/x for ann"),
    ("/var/lib/Jos\u00e9", "/var/lib/Jose\u0301/x for Jose\u0301"), ("/var/lib/ann", "/var/lib/ann; ann"),
    ("/var/lib/ann", "file:///var/lib/ann/x for ann"), ("/var/lib/ann", "/private/var/lib/ann/y ann"),
    ("/var/lib/ann", "-L/var/lib/ann/lib ann"),
])
def test_a_home_outside_the_usual_folders_is_found_with_either_slash_and_composed(home, said) -> None:
    import unicodedata

    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, home), _no_paths(said, home)):
        folded = unicodedata.normalize("NFC", left).lower()
        assert "ann" not in folded and "josé" not in folded, (home, said, left)


@pytest.mark.parametrize("said", ["scp host:~ann/x.txt .", "cc -I~ann/include x.c", "./~ann/x", "a~ann/y"])
def test_a_tilde_home_glued_to_a_flag_a_host_or_a_folder_leaves_the_name_out_of_the_path(said) -> None:
    from openskydive_bridge.watch_area import _no_paths

    for left in (without_paths(said, "/nobody"), _no_paths(said, "/nobody")):
        assert "ann" not in left, (said, left)


@pytest.mark.parametrize("size", [400_000])
def test_many_user_names_sharing_a_start_stay_quick(size) -> None:
    # The alternation of names keeps its shared start ("user..."): a full-width copy of each name, added only when
    # the text has full-width letters, must not break that.
    import time

    from openskydive_bridge.watch_area import without_user_folders

    said = " ".join(f"/home/user{chr(97 + n % 26)}{chr(97 + n // 26 % 26)}{chr(97 + n // 676 % 26)}q/f some words"
                    for n in range(30000))[:size]
    began = time.monotonic()
    left = without_user_folders(said)
    assert time.monotonic() - began < 5  # about 0.5 s on a CI runner; over 10 s when every name is tried at every word
    assert "useraaaq" not in left
