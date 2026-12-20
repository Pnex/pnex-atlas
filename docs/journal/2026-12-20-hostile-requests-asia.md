# Hostile requests in China and Japan (2026-12-20)

## Summary

We sent hostile requests to the servers of China and Japan. The first test (`2026-12-20-hostile-requests.md`) used only Belgium. We found one fault: a text of 101 letters used a core for more than 30 s. We corrected it.

## Method

`tools/fuzz.py` sent Chinese and Japanese texts with changes. After the correction, the two servers received requests at the same time for 45 s.

## Fault

A Chinese or Japanese address has no spaces, so the server cuts it into names of areas. The text "aaaa…市" gives about 100 names of one or two letters. The server then did one Placeholder search of all the names for each name that it removed. Now a text with more than 8 names is not an address (`MAX_AREAS` in `compact.rs`).

## Results

| Measure | Before | After |
|---|---|---|
| China, slowest request | more than 30,000 ms | 1,072 ms |
| Japan, slowest request | 13,354 ms | 2,303 ms |

- After the correction, 182,219 requests gave no `5xx` response and no timeout.
- 1,000 addresses of China and 1,000 of Japan gave the same bytes before and after.

## Remaining limit

In Japan, a text with the word "1" 70 times uses a core for 1 s to 2 s. We measured this with a high load.
