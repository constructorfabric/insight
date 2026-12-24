{#-
  INVARIANT: every collaboration gold model keys a class row through these
  macros. `collab_deliberate_activity` and `collab_metric_evidence` join on
  the key, so a divergence drops a person's days from the derived measures
  without an error.
-#}

{# A chat row with an email keeps the email as its key, so its days meet the
   meeting days of that address. #}
{% macro collab_chat_entity_id() -%}
    if(
        person_key LIKE '%@%',
        {{ normalized_email('person_key') }},
        {{ account_entity_key('account_source_type', 'account_source_id', 'account_id') }}
    )
{%- endmacro %}

{# The account a chat row carries beside its key; '' on an email-keyed row. #}
{% macro collab_chat_row_account(column) -%}
    if(account_source_type = 'email', '', {{ column }})
{%- endmacro %}

{% macro collab_meeting_entity_id() -%}
    if(
        account_source_type = 'email',
        {{ normalized_email('person_key') }},
        {{ account_entity_key('account_source_type', 'account_source_id', 'account_id') }}
    )
{%- endmacro %}

{# The chat rows both models read: a row keyed by its account, or one that
   names an email. #}
{% macro collab_chat_rows_kept() -%}
    (account_source_type != 'email' OR person_key LIKE '%@%')
    AND date IS NOT NULL
{%- endmacro %}

{# The meeting rows both models read. `meeting_reported` comes from these
   rows, so a row the evidence drops must not mark its key here either. #}
{% macro collab_meeting_rows_kept() -%}
    (account_source_type != 'email' OR person_key LIKE '%@%')
    AND date IS NOT NULL
{%- endmacro %}
