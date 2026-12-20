# The merged communes of Belgium (2026-12-20)

## Summary

The Build now gives the name of a merged commune to the WOF communes in its OSM boundary (D87). Belgium gets 11 names, for example "Bilzen-Hoeselt". With one of these names in the text, the correct first venues go from 36 to 43 of 49. The other forms do not change.

## Method

We made the Artifact `2026-W53` of Belgium two times from the same Places table, without and with D87. The same server read the two. The sets are the ones of `tools/quality.py`, with 15,575 texts.

| Texts with a merged commune | Texts | Before | After |
|---|---|---|---|
| Address | 56 | 56 | 56 |
| City | 19 | 18 | 18 |
| Street | 54 | 49 | 49 |
| Venue | 49 | 36 | 43 |

On all the sets, no form is lower. `{v}, {c}` goes from 88.8 to 90.1 %, and `{v} {c}` from 86.7 to 87.2 %. On a sample of 3,000 texts, 12 responses are different, and 2 have another first result.

The gain is smaller than the 88 errors of `2026-12-12-names-of-small-communes.md`. The address texts were already correct before D87.

## Rejected rules

- **A commune with one or more WOF areas of any layer** (33 names). "Anderlecht" gave "Neerpede" first, because WOF has Anderlecht as a `neighbourhood` and the rule did not read this layer.
- **A commune with only villages in WOF** (15 more names). "Rebecq" gave "Enghien" first. The texts with these names had 1 gain and 1 loss.

## Limit

We did not make a Build of France, because the disk does not have the space now. The first rule found 305 communes in France, with "Lamballe-Armor". We did not count them with the final rule.
