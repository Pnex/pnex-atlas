# HTTP compatibility with the Oracle

`tools/compare_http.py` sends 364 requests to PNeX Pelias and to the Oracle of Belgium. They use each route, 7 methods, each parameter with correct and incorrect values, and some headers. The tool compares the status, 9 headers and the full JSON.

| | Before | After |
|---|---|---|
| Same status and same body | 197 | 340 |
| Other status | 36 | 0 |
| Headers of Pelias that were absent | 7 | 0 |

The tool does not compare the `Server` header or the order of the JSON keys. In a reverse response, it ignores the order of Places at the same distance. This last rule came after the first measurement. About 60 reverse and nearby requests had this order difference, some of them with other differences. Thus a part of the increase comes from the tool.

## Faults corrected

- The responses had no CORS headers, and `OPTIONS` gave 405. A web page of another site could not read the API.
- The URL in `geocoding.attribution` gave 404.
- `/`, `/v1/`, `/status/` and `/V1/Search` gave 404. An unknown path gave an empty body.
- `debug` had no effect, also with an incorrect value.
- `categories` did not add `category` to the Features.
- `/v1/nearby` used `boundary.gid`, but Pelias ignores it with a warning. Its `querySize` had a minimum of 2, not 20.
- `/v1/place` accepted `ids` two times.
- `size[a]=1` gave a warning, not an error.
- A response with an error did not have the `parsed_text` of the Parser.

## Differences that stay

| Requests | Cause |
|---|---|
| 9 | `geocoding.debug`: it contains the Elasticsearch queries of Pelias |
| 4 | the page of credits has our text |
| 5 | D67: the minor venues come last in autocomplete |
| 2 | D63 and D65: results that Pelias does not give |
| 4 | Places with the same score or the same distance, at the end of the list |

The parity on texts did not change. The first label is the same for 190 of 200 autocomplete texts and 196 of 200 search texts. It is also the same for 198 of 200 Admin areas and 190 of 190 structured requests.

## The Oracle on port 4000

This process started before Elasticsearch was ready. Thus it did not discover its layers, and `geocoding.query.layers` has the default list of 20 layers. The measurements of this page use a second Oracle API, started after Elasticsearch. Restart `pelias_api` before you compare `layers`.
