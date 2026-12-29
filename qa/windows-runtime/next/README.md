# Plans for the rest of the migration

Working notes, not a description of the app. Each file says what is decided. Check it against the code first.

1. [round-21.md](round-21.md): the behaviour that Python had and the native build lacked, by stream, with the decisions.
   Done, see [the record](../migration-21.md). [parity.md](parity.md) is the audit behind it.
2. [one-build.md](one-build.md): remove the code that can still start Python or C# on Windows.
   Done, see [the record](../migration-22.md).
3. [optimize.md](optimize.md): make every metric better than in the original build of its phase.
   The code is in, see [the record](../optimize-23.md). Its review and the numbers from a real PC are still to come.
4. [windows-checks.md](windows-checks.md): what a person has to check on a real Windows PC, in Thai, with the 15 steps to do first.

[driver-decisions.md](driver-decisions.md) has the decisions P1 to P20 that the comments and reports about the Rust driver name.
