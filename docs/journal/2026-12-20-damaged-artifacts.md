# Damaged Artifacts (2026-12-20)

## Summary

We gave damaged Artifacts to a server in service. Before the correction, the server did a Swap to an Artifact with a damaged Index, and it gave no error. Now it refuses the Artifact and stays on the old one (D83).

## Method

A server of Greece reads a local Channel each 2 s. We change the Channel, we wait some seconds, then we send one search. We wrote 64 KiB of random bytes in one entry of each damaged Artifact.

| Channel | Before | After |
|---|---|---|
| Incorrect JSON | old Artifact | old Artifact |
| File that does not exist | old Artifact | old Artifact |
| Damaged `placeholder/tokens.sqlite3` | old Artifact, error of SQLite | old Artifact |
| Damaged Index (`.term`, `.idx`) | **Swap with no error** | old Artifact, error of the `sha256` |

The server answered to the search after each step.

## Other corrections

- A panic during a load stopped the thread that reads the Channel. The server stayed on its Week, with no message. Now the panic is an error of the load.
- The server copied an Artifact that always fails at each read of the Channel. For 5 GB each 5 minutes, this is 1.4 TB for each day. Now the time between two loads doubles, up to 1 h.

## Remaining limits

- At its first start, the server answers before the end of the copy. Thus the first responses can use bytes with no check. The server then finds the error, writes it in the log and copies the file again.
- The Artifacts from before this change have no hash for each entry. The server reads them with no check.
