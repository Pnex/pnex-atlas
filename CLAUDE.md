# pnex-atlas

PNeX Atlas is one product with four Services. The operator starts one of them or more. See `overview.md` D92.

- **Geocoder**: a geocoder with the Pelias `/v1/*` API, and the APIs of Nominatim, Photon and Addok (D69). It replaces the Pelias stack (Node.js services + Elasticsearch). libpostal is linked in the binary.
- **Router**: a routing service with the Valhalla API. The Valhalla library is linked in the binary, behind the `routing` cargo feature (`routing.md`).
- **Basemap**: the background map (vector tiles, styles, fonts, icons) from PMTiles files (`basemap.md` D97).
- **Transit**: the journeys of the public transport with the API of MOTIS (`transit.md` D164).

`task build` reads the open data and generates the files for S3 each week: one Artifact per Service. `geo run` is the application in production: it serves the API of each Service from one link, its Artifact on S3. We put the weekly files on S3 and in a torrent.

Start with `docs/architecture/overview.md` (lexicon, component map), then `docs/architecture/roadmap.md` (what comes next).

## Docs: English ASD-STE100 + Mermaid (permanent rule)

Every document in `docs/` (technical spec, PRD, architecture) follows ASD-STE100 Issue 9. Mix: about 80 % STE prose, 20 % usual dev form (tables, code blocks, routes, env vars, schemas).

Writing (rule number in brackets):
- **One word = one meaning** [1.3, 1.11, 9.4]: use the lexicon in `overview.md` §2 and the terms in the Concepts section of the document. Never two names for one thing. Never a synonym to vary the style. Use the STE dictionary words when a general word is necessary. An identifier in `code` stays as it is.
- **Technical names** [1.9, 1.10]: short and clear. No team slang. Define a new term in Concepts before its first use.
- **One action = one verb** [3.7]: "delete the block", never "perform the deletion of the block".
- **Short sentences**: 20 words maximum in a procedure [5.1], 25 in a description [6.3]. An identifier, a number with its unit, a title or a text in parentheses counts as one word [8.5, 8.6].
- **Procedure**: one instruction per sentence [5.2], in the imperative [5.3]. If the reader must know a condition first, put the condition first, then a comma [5.4]. A note gives information, never an order [5.5].
- **Active voice** [3.6]: the subject does the action. Use the passive only in a description, and only if the actor is unknown.
- **Simple tenses** [3.2, 3.4]: present, simple past, simple future. No "-ing" verb forms, except in technical names. No "should" or "would": a requirement says "must", an option says "can".
- **Description**: give the information step by step, one topic per sentence [6.1]. Use key words to structure [6.2]. A paragraph has one topic [6.5] and 6 sentences maximum [6.6].
- **Complex text → vertical list** [4.3]. Use connecting words between sentences of one topic [4.4].
- **Noun clusters** [2.1, 2.2]: 3 words maximum. Write a longer technical name in full one time, with its short form.
- **No ellipsis** [4.2, 4.5]: do not omit the subject, the verb or the article to make a sentence shorter.
- **No semicolon** [8.1]: write two sentences.
- **Warning** [7.1–7.3]: a level word (`**Danger:**` data loss or data leak, security fault; `**Caution:**` failure, degraded service), then the instruction or the condition, then the risk.
- Identifiers, routes, types, env vars, error codes: in `code`, as written in the code.

Template (sections in this order; omit an empty section):
1. **Summary**: 3 to 5 sentences (what, for whom, why).
2. **Concepts**: one term per line with its definition, then one diagram of the relations (`classDiagram` or `flowchart`).
3. **Operation**: one diagram per flow or life cycle (`sequenceDiagram`, `stateDiagram-v2`, `flowchart`), then the text that explains it.
4. **Requirements**: numbered, one per line, verifiable ("X must …").
5. **Decisions**: the Dn of the domain, each with its title and one line that says what was decided.
6. **Interfaces**: routes, schemas, configuration (usual dev form).
7. **Remaining work** and open questions.

Mermaid:
- Each concept with more than two actors, a life cycle or a flow gets a diagram. Never ASCII art.
- One diagram = one idea, 15 nodes maximum, short labels with the words of the text.
- A diagram **replaces** a list that describes a flow, a sequence or a life cycle. Keep in text only what the diagram does not show (conditions, limits, reasons).
- `flowchart`: header `---` / `config:` / `  layout: elk` / `---`.

Change to an existing doc:
- A doc describes the **current state**. Delete old content: delivered plan, old status, rejected option, history. Git keeps it. No "History" section.
- Keep each decision in the doc, with its number Dn, its title and one line. If a decision is cancelled, the line says what replaced it.
- The doc must become shorter, not longer.
- Before you rename, merge or move a doc or a heading, search its path and its `§n`. Update all the references (code, tests, CLAUDE.md, other docs) in the same commit.
- Do not make a choice that belongs to the user: put it in "Remaining work".

## Two words with a fixed meaning

- **Build** = the generation of the files for S3 (`task build`, which chains `geo fetch`, `ingest`, `index`, `gate`, `publish`). **Run** = the application in production (`geo run`). Nothing else.
- Never use "run" for anything else, not even as a verb: write "execute" ("the Stage executes").

## Organisation of `docs/`

- `docs/architecture/`: one doc per domain, all with the template above. Put a new topic in the doc of its domain first. Make a new doc only for a new domain.
- Each Dn is in the "Decisions" section of its domain doc. The numbers are global and never reused. Next free number: **D185**.
- `docs/journal/`: dated records (inventories, audits, benchmarks, field tests). Do not rewrite them. Add new ones.
- `roadmap.md` says only what comes next: one line per domain, with a link to the "Remaining work" section of its doc.
- Lint: `vale sync` one time, then `vale docs/ CLAUDE.md`.

## Code

- Code, comments, log messages, errors, identifiers and commit messages are in English.
- Before each commit, execute `cargo fmt --all` (settings in `rustfmt.toml`). `cargo fmt --all --check` must give no difference.
- Commits: Conventional Commits (`feat`, `fix`, `perf`, `refactor`, `docs`, `test`, `build`, `ci`, `chore`), scope = crate or domain.
- If a code change changes a behaviour in `docs/`, update the doc in the same commit.
