{# Source-agnostic file classification for git metrics. Lives in gold-side
   macros deliberately: silver class tables are incremental, so a taxonomy
   baked at staging time would only apply to newly synced rows; computed in
   a gold view it applies retroactively on every read.

   Precedence: vendored -> test -> docs -> config -> code -> other.
   A documentation extension wins over the test rule. `vendored` wins
   over everything so machine-produced content (vendored deps, build output,
   generated code, minified assets) never inflates authored line counts, no
   matter its extension or folder — a `.js` under `node_modules/` is vendored,
   not code. A `.yaml` file under `tests/` is test.
   A `.md`, `.mdx`, `.rst` or `.adoc` file is docs.
   Labels are static product vocabulary, not source data. #}

{% macro git_vendored_path_regex() -%}
{{ return(git_path_patterns_regex(var('git_vendored_path_patterns'))) }}
{%- endmacro %}

{% macro git_code_path_regex() -%}
{{ return(git_path_patterns_regex(var('git_code_path_patterns'))) }}
{%- endmacro %}

{% macro git_test_path_regex() -%}
{{ return(git_path_patterns_regex(var('git_test_path_patterns'))) }}
{%- endmacro %}

{% macro git_docs_extension_regex() -%}
{{ return("'(?i)\\\\.(md|mdx|rst|adoc)$'") }}
{%- endmacro %}

{% macro git_path_patterns_regex(patterns) -%}
{%- if patterns | length == 0 -%}
{# An empty group `(?i)()` matches every path. `[^\s\S]` matches none: RE2 has
   no lookahead. The backslashes are doubled for the ClickHouse string literal. #}
{{ return("'[^\\\\s\\\\S]'") }}
{%- else -%}
{{ return("'(?i)(" ~ (patterns | join('|')) ~ ")'") }}
{%- endif -%}
{%- endmacro %}

{% macro git_file_category(path_expr) %}
multiIf(
    match({{ path_expr }}, {{ git_vendored_path_regex() }}), 'vendored',
    (
        match({{ path_expr }}, {{ git_test_path_regex() }})
        AND NOT match({{ path_expr }}, {{ git_docs_extension_regex() }})
    ), 'test',
    (
        match({{ path_expr }}, {{ git_docs_extension_regex() }})
        OR match({{ path_expr }}, '(?i)(^|/)docs/')
    ), 'docs',
    match({{ path_expr }}, '(?i)(\\.lock$|package-lock\\.json|yarn\\.lock|poetry\\.lock|\\.ya?ml$|\\.toml$|\\.cfg$|\\.ini$)'), 'config',
    match({{ path_expr }}, {{ git_code_path_regex() }}), 'code',
    'other'
)
{% endmacro %}

{% macro git_file_category_label(category_expr) %}
multiIf(
    {{ category_expr }} = 'code', 'Code',
    {{ category_expr }} = 'test', 'Tests',
    {{ category_expr }} = 'config', 'Configuration',
    {{ category_expr }} = 'docs', 'Documentation',
    {{ category_expr }} = 'vendored', 'Vendored / Generated',
    {{ category_expr }} = 'other', 'Other',
    {{ category_expr }}
)
{% endmacro %}

{# Display label for the git `branch_scope` dimension. `default` is work that
   reached the repository's default branch, `non_default` is work that has not
   — so a commit moves from one to the other when its branch merges, and a
   past period's split shifts as branches land. #}
{% macro git_branch_scope_label(scope_expr) %}
multiIf(
    {{ scope_expr }} = 'default', 'Default branch',
    {{ scope_expr }} = 'non_default', 'Other branches',
    {{ scope_expr }}
)
{% endmacro %}

{# Display label for the git `source` dimension. Static product vocabulary
   (same rationale as the category labels), centralized so the gold view
   carries no inline vendor mapping. #}
{% macro git_source_label(source_expr) %}
multiIf(
    {{ source_expr }} = 'github', 'GitHub',
    {{ source_expr }} = 'gitlab', 'GitLab',
    {{ source_expr }} = 'bitbucket_cloud', 'Bitbucket Cloud',
    {{ source_expr }}
)
{% endmacro %}

{# The two-hour block a timestamp falls in, as the value a dimension carries.
   Shared with the CI evidence model so one heatmap component reads both. #}
{% macro hour_block_value(ts_expr) %}
leftPad(toString(intDiv(toHour({{ ts_expr }}), 2) * 2), 2, '0')
{% endmacro %}

{% macro hour_block_label(ts_expr) %}
concat(
    leftPad(toString(intDiv(toHour({{ ts_expr }}), 2) * 2), 2, '0'),
    '–',
    leftPad(toString(intDiv(toHour({{ ts_expr }}), 2) * 2 + 2), 2, '0')
)
{% endmacro %}
