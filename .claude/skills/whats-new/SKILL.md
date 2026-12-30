---
name: whats-new
description: Collect and write the What's new notes of an Insight release from the merged changes of constructorfabric/insight — find which weekly releases have no notes yet, name each one, pick what a reader of the product would notice, write it in the voice of the product's What's new page, and hand it over for review. Use whenever the user asks for what's new, release notes or a changelog of Insight, asks what shipped in Insight in a week or since a release, wants the gaps in What's new filled, or prepares the weekly Tuesday release, in English or Russian ("собери what's new", "заполни гепы", "что вошло в релиз").
user-invocable: true
allowed-tools: Bash, Read, Write, Edit, Skill, AskUserQuestion
---

# Insight What's new

Insight releases every Tuesday. Each release has one What's new entry, shown in the product under Manage, What's new, and repeated in the GitHub release. This skill writes that entry. The steps of the release itself are in [docs/operations/releasing.md](../../../docs/operations/releasing.md).

## 1. Find the gap

Fetch this repository, then read everything from `origin/main`; the checked-out branch can be old. `origin` here is `constructorfabric/insight`. When it is your fork, use the remote of that repository instead, and pass its `main` to the script with `--ref <remote>/main`.

```bash
git fetch origin --tags
git show origin/main:src/frontend/src/locales/en/translation.json | jq '.whats_new | .title, .stamp.release'
git tag --list '2[0-9].*' --sort=-creatordate
```

The release in `stamp.release` is the last one with notes. A release covers everything after the previous release's tag, up to its own insight version. Ask the user which insight version is being released when they have not said.

When Tuesdays after the last tag have no tag of their own, their releases were not recorded. Ask the user which insight version was released on each of them. `--since` also accepts a commit: for a release with notes and no tag, pass the build SHA from the title of its `chore(release): umbrella <version>` commit. Also look for an open pull request that already writes the notes.

Name each release by the rules in [Names and versions](../../../docs/operations/releasing.md#names-and-versions). Give the insight version to the reviewer, never to the reader of the notes.

## 2. Collect the changes

```bash
python3 ${CLAUDE_SKILL_DIR}/scripts/collect.py --clone . \
  --since <previous release tag> --release <Tuesday>=<insight version> --out <empty scratch folder>
```

The script needs Python 3.11 or later and an authenticated `gh`. Repeat `--release` for each release, oldest first, such as `--release 2027-01-12=0.8.40`. It writes one digest per release. A digest holds the description of each feature, fix and performance change, and the titles of the rest.

`[CUT SHORT]` marks a missing end and `[EMPTY]` a missing description. A step the reader must take before the upgrade often sits in that end. Open the pull request before you keep or drop such an item: `gh pr view <number>`. `ALSO CONTAINS` names other pull requests that the commit text mentions. Some of them were merged inside this one, and its description can leave them out: open them. `NO PR FOUND` means the digest holds the commit text instead.

Read every digest in full, the titles-only list too. Visible changes hide under `refactor` and `chore` titles, such as a removed page or a new look. Open every such pull request whose title says remove, drop, delete or retire: an upgrade that deletes user data can be titled `refactor`. Read what each release added to `deploy/HELM_DEPLOY.md` for the same reason.

Then list the interface texts that each release added or removed. A description can miss a change that the pull request picked up later, or promise one that was taken out. When the title of the pull request and the commit differ, check the code. `<from>` and `<to>` are the two commits in the digest's first line.

```bash
texts() { git show "${1}:src/frontend/src/locales/en/translation.json" | jq -r 'del(.whats_new) | .. | strings' | sort -u; }
diff <(texts <from>) <(texts <to>)
```

Keep the braces in `"${1}:src"`. Without them zsh reads `:s` as a modifier and the command fails.

## 3. Choose what goes in

Ask of each change: would a person who uses or administers Insight notice it? Keep it only if yes.

- **Highlight:** at most three in a release: what most readers will notice, or a key number that now means something else. A reader takes in three items; nine hide each other. The rest goes to other changes, one line each. A fix to how an existing metric counts is one of those lines.
- **What stops working:** something a reader had and loses, such as old links, a token or an API. Use this section only when there is such an item. These items do not count towards the three.
- **Other changes and fixes:** a small visible change, or a fix for something a reader could have met.
- **Leave out:** CI, tests, refactors, security hardening, alerts and tools for operators, performance work with no visible effect, syncs that failed and work again, connectors whose data no page shows yet, chart values, and support for several organizations on one installation.

Then check each kept item:

1. **Is it on by default in that release?** Read `frontend.nav.hide` and `frontend.nav.planned` in `charts/insight/values.yaml` at the build commit. An item listed there is hidden from most readers. Leave it out until the release that removes it from the list. A component can also hide a feature by itself: search its code at the build commit for `showPlanned`. The switches `global.sqlApi`, `global.mcp` and `global.insightV3Core` do not hide a feature from the notes. Say in the text when a feature needs the SQL API turned on.
2. **Did it work in that release?** Search the titles in the later digests for the same scope or feature name, and read each fix or revert you find. Announce a feature in the release where it first worked. A fix that did not take effect belongs to the release of the one that did.
3. **Who can use it?** Say so when only administrators can use it, or when an administrator must turn it on first.
4. **Does it break something?** A removed API, token, page or custom metric must be in the notes, under What stops working, with what the reader should use instead. What to do before the upgrade goes in `operators.md`. Report a removed chart value to the user instead: only an operator meets it.
5. **Does it move old numbers?** Say which way they move.
6. **Can the reader see it?** New data that no page or metric uses yet is not a highlight, unless it is a whole new connector. Then say that no built-in page shows it yet.

Merge the pull requests of one feature into one item. A feature that grew over several releases gets one item in each release, saying only what that release added.

## 4. Write

Read the two newest entries in `translation.json` first and match them. The shape of a release:

- **Summary:** one line under 12 words, naming the two or three biggest items.
- **Sections:** People, Dashboards, Development, Delivery, Collaboration, AI & Cost, Connectors, Identity, Platform. Use the ones that have highlights, in order of weight. What stops working comes last.
- **Highlight:** a title of one to four words naming the feature, then one or two short sentences. When only administrators can use it, end the title with "(administrators)" and address them as "you".
- **Other changes and fixes:** one-line bullets that start with a verb in the past tense: Added, Changed, Renamed, Removed, Fixed. A Fixed bullet names the symptom the reader saw, not the cause.

Rules for the text:

- Say what the reader can do now, in the words the interface uses. Check labels in `translation.json` and metric names in `src/backend/services/analytics/src/domain/metric_definitions/registry.yaml`, both at the build commit.
- In a highlight, do not tell how it worked before. Nowhere name internal parts, models, tables, tickets or pull requests.
- State a fact only when the pull request or the code states it. When they disagree, the code wins.
- Do not add a known issues section, on the page or in the GitHub release. Readers look for open bugs in GitHub issues.
- The notes are public. Nothing from a customer or a real stand goes in: no names, no counts, no observed behaviour.
- Write for a person who uses the portal. Leave out permission names, endpoints, settings and upgrade steps. Collect the steps to take before the upgrade in a separate `operators.md` beside the draft, and give it to the user with the notes. The GitHub release publishes that list under "Before the upgrade", so it is public too.
- Build every highlight from two parts, in this order: what the reader can do now, and what does not work yet or does not count. When a feature covers only some cases, list the cases that work: "You can now set up these connectors yourself: Jira, GitHub, Zoom", not "Not available there yet: Slack, GitLab". Name a release for the rest only when the user gives it. Look for it under "Out of scope", "Not covered" and "Known gaps" in the pull request, and state it only when it was still true in that release.
- When a feature is set up only through MCP, or an administrator must turn it on first, say so. A reader would look for it in the portal.
- Leave out how the feature works inside, such as a check it runs after a save, what is stored, or how accounts are compared. Test each sentence: would the reader do or expect something else without it? If not, delete it.
- A quiet week gets a short entry. Do not pad it.

Keep the draft in one JSON file, with the source pull requests beside each item, so the reviewer can check any line:

```json
[{"release": "27.1.2", "date": "2027-01-12", "insight_version": "0.8.40", "summary": "…",
  "sections": [{"title": "Dashboards", "items": [{"title": "…", "text": "…", "prs": ["https://github.com/…/pull/369"]}]}],
  "other": [{"text": "…", "prs": ["…"]}],
  "left_out": [{"what": "…", "why": "…", "prs": ["…"]}]}]
```

## 5. Hand over for review

First have a fresh subagent check the draft. Give it the draft file and the digests, and ask for statements that are wrong, overstated, missing a condition, or in the wrong week, and for visible changes the draft missed. Confirm each finding in its pull request before you change the text.

Show the user the releases in order, each entry as the product will show it. The pull request links stay in the draft file. Name what was left out, and ask the questions only the user can settle. When the user corrects something, change the draft file first, then show the entry again.

Stop here until the user approves the text.

## 6. Publish, after approval

Work in a separate branch or worktree. One pull request changes these files together:

- `src/frontend/src/locales/en/translation.json` and `src/frontend/src/screens/whats-new.tsx`: the newest release becomes the current entry. The previous current entry and the releases between them move to the top of the history, newest first.
- The same `translation.json`: correct a statement in an earlier entry that a newer release made false.
- `src/frontend/src/screens/whats-new.test.tsx` and `src/frontend/src/components/portal/manage-view.test.tsx`: they assert the title, the stamp and the texts.

The released build must contain these notes, or the product shows the previous entry. Release the first build made after this pull request merges. Then run the script again up to that build, and add what else got in.

Continue with the choice of the build in [docs/operations/releasing.md](../../../docs/operations/releasing.md#3-choose-the-build). The next release starts from the tag of this one, so offer the GitHub release when the notes are merged. Create it only when the user asks for it by name.
