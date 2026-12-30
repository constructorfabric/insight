# Weekly release

Insight releases every Tuesday. A release is one published build of `main`. The
build contains its own What's new entry, and a GitHub release points at it.

A maintainer approves two steps: the text of the notes, and the publication of
the GitHub release.

## Names and versions

| | Example | Where it appears |
|---|---|---|
| Release name | `27.1.2` | What's new, the GitHub release and its tag |
| Insight version | `0.8.40` | The Helm chart |

The release name is `YY.M.N`: the year, the month, and the number of the release
in that month.

- The month is the month of the Tuesday.
- `N` continues from the highest tag of that month. A new name sorts above every
  existing name.

## 1. Write the notes

Run the [`whats-new`](../../.claude/skills/whats-new/SKILL.md) skill. It collects
the changes since the last release tag and drafts the entry. A maintainer
approves the text.

The skill also writes the list of steps that an operator does before the upgrade.
What's new does not contain them. The GitHub release publishes them in
[step 4](#4-draft-the-github-release). Examples are a new permission in a source
system, a new secret, or data to export.
[HELM_DEPLOY.md](../../deploy/HELM_DEPLOY.md) at the released version has the
steps for the chart.

## 2. Merge the notes

Open one pull request with the new entry. Look at the page in a browser before
the merge.

## 3. Choose the build

Release the first published build whose source commit contains the notes. An
earlier build shows the previous entry in What's new.

The workflow
[Build images and release Helm](https://github.com/constructorfabric/insight/actions/workflows/build-images.yml)
publishes a build. It then commits the version to `main` with this title:

```text
chore(release): umbrella <insight version> (build <date>-<source commit>) [skip ci]
```

Compare the source commit in that title with the merge commit of the notes:

```sh
git fetch origin
git merge-base --is-ancestor <merge commit of the notes> <source commit> && echo "contains the notes"
```

A build takes about an hour, and it can wait for the build before it. A newer
push to `main` replaces a build that waits. The version number is known only
after the build is published.

Then examine the build:

1. The build run is green. Before it publishes the chart, the run tests the data
   path and installs this chart on the test stand.
2. A run of **Functional K3s Smoke** that installed this version is green. The log
   of the deploy step names the version. A newer publication can replace a run
   that waits. If this version has no run, choose a later build that has one, and
   examine that build from the first check.
3. A run of **E2E compose stand** is green on a commit that contains the source
   commit of the build. If no such run exists, start the workflow manually on
   `main`.
4. No security scan reports a new finding that blocks a merge.
5. The collection script of the `whats-new` skill, run again up to this build,
   shows no visible change that the notes miss. If the notes miss a change, add it
   to the notes and choose the next build. Do not leave it for the next release:
   the next collection starts from this tag and does not show the change.

If a check fails, find the cause. Merge the fix to `main`, and release the first
build that contains it.

## 4. Draft the GitHub release

Create a draft with the release name. Its target is the `chore(release)` commit
of the build. Its text is the text of the What's new entry. If the release has
steps for the operator, add them at the end in a section with the title
"Before the upgrade".

```sh
gh release create <release name> --draft \
  --target <full SHA of the chore(release) commit> \
  --title "<release name>" --notes-file <file>
```

The release text is public. [AGENTS.md](../../AGENTS.md) lists the information
that it must not contain. Known problems stay in GitHub Issues.

## 5. Publish the GitHub release

Install the build in a deployed environment and examine it there. Then publish
the draft.

Publication creates the tag. The next release collects its changes from that
tag, so examine the target commit first.

If the environment shows a defect that stops the release, do not publish the
draft. Then do these steps:

1. Merge the fix to `main`. If readers can see the fix, add it to the notes.
2. Choose the build again.
3. Change the target of the draft to the new build.
4. Update the text of the draft from the approved entry and the list of steps for
   the operator.
