{# Join condition matching a merged pull request to the commit its merge
   produced, for the two models that need that commit: git_derived_commits and
   git_superseded_file_changes.

   WORKAROUND: the reported hash is RESOLVED against the collected commit, not
   compared to it. Bitbucket Cloud answers `merge_commit.hash` with a
   12-character prefix where GitHub answers the full 40, so an equality join
   matches no Bitbucket result at all.

   INVARIANT: a reported hash has 7 characters or more, the shortest default
   abbreviation of git. The first 7 characters are the hash key of the join.
   Without that key, ClickHouse pairs each request with every commit of its
   repository.

   Scoped to the request's own repository: a prefix is a weak key, and a commit
   in another repository that happens to share it is another author's work.
   The caller decides what to do when more than one commit matches — both
   callers refuse to mark anything. #}
{% macro git_merge_result_match(request, commit) -%}
{{ commit }}.insight_tenant_id = {{ request }}.insight_tenant_id
        AND {{ commit }}.insight_source_id = {{ request }}.insight_source_id
        AND {{ commit }}.project_key = {{ request }}.project_key
        AND {{ commit }}.repo_slug = {{ request }}.repo_slug
        AND {{ commit }}.data_source = {{ request }}.data_source
        AND substring({{ commit }}.commit_hash, 1, 7) = substring({{ request }}.merge_commit_hash, 1, 7)
        AND startsWith({{ commit }}.commit_hash, {{ request }}.merge_commit_hash)
{%- endmacro %}
