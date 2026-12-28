# Voice comparison data

[Unicode Character Database 15.0.0](https://www.unicode.org/Public/15.0.0/ucd/)
supplies the character properties for the Windows voice comparator.
[LICENSE-UNICODE](LICENSE-UNICODE) contains the Unicode copyright and
permission notice. The installer inventory uses the same notice in
[Unicode-3.0.txt](../../../scripts/license-texts/Unicode-3.0.txt).

[The generator](../../../scripts/voice_unicode.py) queries the standard
Unicode interfaces in the existing CPython 3.12 development environment.
It emits only Unicode data. It skips identity mappings, expands compatibility
decompositions, excludes canonical pairs that do not compose in NFC, and
stores default full case folding separately. The Rust code handles Hangul
syllables algorithmically. No Python source or executable is copied.

Ordinary builds compile the checked-in text. To verify the tables under
the Windows resource guard, use the development interpreter with
`-I -B -S scripts/voice_unicode.py --check`. Omit `--check` only to
regenerate the file. The reported SHA-256 uses UTF-8 and LF line endings.
Run `-I -B -S qa/check_voice_unicode.py` with the release speech DLL
under the same guard to compare the native implementation with CPython.
