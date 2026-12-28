# Patches to the computer-use driver

Run `python3 scripts/computer_use_patches.py ref` from the repository root to see the computer-use
commit for this platform. macOS uses `ref` in `scripts/computer-use.ref`. Linux setup, builds
and CI use `linux_ref` until the [desktop demos](../../qa/demo/README.md) have been recorded with the new
prompts and tool descriptions. Keep each patch compatible with both commits and list both in its note.

When a pinned commit needs a
change that upstream does not have yet, the change lives here as a patch, and is offered upstream too.

Every setup and runtime build applies the `*.patch` files here in name order, with `git apply`, through
`scripts/computer_use_patches.py`: `setup-agent.sh` and `bundle-runtime.sh` (macOS, Linux). The Windows app does not
build this driver. Its desktop control is Rust code in the app. A patch that does not apply stops the setup or build with its name and git's
reason. A checkout already patched is found so and left as it is. git apply needs neither sed nor bash, and reads
and writes files through git's own line-ending conversion, so a Windows checkout with CRLF line ends is patched
like any other.

A patch's edits are not the user's own: when the pinned commit changes, setup undoes them (and removes the files a
patch added) before it moves the checkout, then applies the patches again. It knows them by the tree it recorded
in the checkout (`refs/vayun/patched`), so this holds after the patches here have changed too.

## The patches

Each patch's note says what it does in full. In short:

- `0002-click-and-read-without-waits.patch`: a click or read can skip the driver's fixed waits.
  On Windows a worker without global input also rejects requests to bring a window forward on read.
- `0003-end-what-a-call-leaves-running.patch`: what a `computer_use` call leaves running is ended when the call
  ends.
- `0004-start-the-helper-outside-the-worker.patch`: the MCP session starts the native helper, not the worker.
- `0005-pass-the-desktops-application-directories.patch`: the MCP server gets the host's `XDG_DATA_HOME`,
  `XDG_DATA_DIRS`, `XDG_CONFIG_HOME`, `XDG_CONFIG_DIRS` and `XDG_CURRENT_DESKTOP`. Without them, it could not
  list or launch Linux apps found only through them, such as Ubuntu's snap Firefox and Flatpak apps.
- `0006-use-pillow-13.patch`: the driver uses Pillow 13, for its security fixes, on Linux in the desktop driver's own
  copy too.
- `0007-list-installed-apps-by-their-localized-name.patch`: on macOS an app that is not running is listed and found
  by the name the user sees (计算器), not only by its English bundle name (Calculator), which stays an alias.
- `0008-prestart-a-clean-worker-after-reset.patch`: with `COMPUTER_USE_PRESTART_WORKER=1` (the bridge sets it on
  macOS and Linux), a reset starts the next clean worker and its native connection, so the next task's first call
  does not wait for them. Not on Windows: that worker's native driver would start without the session's input guard.
- `0009-disable-session-journal.patch` stops this fork's MCP driver from writing step code, typed text and
  window observations to disk, even with `COMPUTER_USE_LOG_DIR` set. The bridge checks the revision in
  `diagnostics.py` before using the driver. Existing logs, temporary files and app history are separate.

## Adding a patch

1. In a checkout of the pinned commit, make the change and test it on every system it touches.
2. `git diff > scripts/computer-use-patches/NNNN-short-name.patch` (the next number; LF line ends). For a new
   file, `git add -N` it first.
3. Above the first `diff --git` line, write the note (git apply skips it), in English and so that it can serve as
   the upstream pull request's description: what happens, numbers measured, that the default does not change:

   ```
   What: what it fixes or adds, and for whom.
   Default behaviour changed: no (or what changes, and why that is safe).
   Systems: which systems use the files it changes; it is applied on macOS and Linux.
   Driver commit: <the full commit in scripts/computer-use.ref>
   Upstream: the issue or pull request that carries it (TODO until there is one).
   Remove when: the pinned commit has it upstream (or what else makes it unneeded).
   ```

4. Raise `SETUP_VERSION` in `scripts/start.sh`, so that development setups apply it. Each one then runs
   `scripts/setup-agent.sh` again, which also rebuilds the native helper: say so in the pull request, since on macOS
   the rebuilt helper may need Accessibility and Screen Recording granted again.
5. `python3 -m unittest discover -s scripts/tests -p 'test_computer_use_*.py'`. CI's `driver-patches` job fetches
   the pinned commit and checks that every patch applies to it, on Ubuntu.

Patches should not change the same lines as each other: each is checked on its own on a checkout that has edits of
its own.

## Moving to another driver commit

1. Change `ref` in `scripts/computer-use.ref` and raise `SETUP_VERSION` in `scripts/start.sh`.
2. For each patch: if upstream now has the change, delete the patch. Otherwise apply it to the new commit
   (`git apply -3` helps), make it again from `git diff`, keep its note, and set its `Driver commit:` line to the
   new commit.
   Setup tells the two apart: a patch upstream already has stops it with "already in computer-use …: upstream has
   this change. Delete the patch"; one that no longer applies names the commit it was made for. Upstream may fix
   the same thing another way (develop made the Swift property `private(set)`), and then the patch only stops
   applying: read the change upstream before you make it again.
3. Check what Vayun reads from the driver's output against the new commit: the bridge parses read results
   and captions as text (`point_check.parse`, `window_frames`, `app_selector`). Run the live tests
   (`scripts/test-live.sh`) on each system.
4. Run the tests above; CI's `driver-patches` job checks the result against the new commit.
