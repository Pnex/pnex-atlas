# Chinese cities in search (2026-12-20)

## Summary

`/v1/search` put many Chinese cities after villages with the same English name. Two changes correct the order. The English names of the cities with a correct first answer go from 41.3 to 51.5 %. The other regions stay the same or become better.

## Causes

1. D79 put the areas with the text in their displayed name first. WOF displays "Qinting" for the city that OSM names "Lianhua". Thus nine other areas with the name "Lianhua" came before this city. Now the OSM name has the same effect as the displayed name.
2. A `town` with no population in OSM got 5,000 people (D77). At this limit, Pelias puts each `locality` before a `localadmin`. Thus the town "Anji" came before "Anji County", which has 256,000 people. Now a town gets 4,999.

## Results

The two lines of the cities have all the texts. The lines of the towns have a sample. The server changed the value 5,000 to 4,999 when it read the Artifact, because the Artifacts are from before the change.

| China, text (`tools/quality.py`) | Texts | Before, first | After, first | Before, first 10 | After, first 10 |
|---|---|---|---|---|---|
| City, English name | 3,175 | 41.3 % | 51.5 % | 66.4 % | 69.1 % |
| City, local name | 3,181 | 61.8 % | 62.2 % | 64.6 % | 64.6 % |
| Town, English name | 2,144 | 42.0 % | 43.5 % | 72.5 % | 73.2 % |
| Town, local name | 1,861 | 57.0 % | 56.9 % | 72.1 % | 72.1 % |

| Region | Texts | Gained | Lost |
|---|---|---|---|
| China | 10,510 | 413 | 48 |
| Greece | 4,327 | 56 | 14 |
| Japan | 7,849 | 19 | 7 |
| Belgium | 5,643 | 0 | 2 |
| Virginia | 16,141 | 0 | 0 |

Most of the lost texts have another area with the same name. In Belgium, "Saint-Gilles" gives "Sint-Gillis" of Brussels first, which is the same commune.

## Rejected rule

We also tried to keep an area with a second name first if it has 10 times more people. China: the English names of the cities go to 54.0 %. The other regions only lose: "Fairfield" gives "Sandston" in Virginia, "Fernelmont" gives "Forville" in Belgium. In China, "Panyu" gives "Guangzhou". A second name is often an old name.

## Remaining errors

1. Many cities have the same English name. Five cities have the name "Qingyuan". One text has one first answer, thus the maximum is 88.7 %.
2. For 638 of the 2,808 different English names, none of the first 40 answers is the city. For 889 of the 3,148 different local names, the response has no area. WOF often has no area for these cities and districts.
