{#- The vendor limit a Claude Team seat carries into class_ai_overage and
    class_ai_overage_daily. Gold reads both, so both read it here.

    WORKAROUND: the vendor keeps a member's own limit after its seat tier is
    removed, and a ceiling in the class marks a billed tier. -#}
{% macro claude_team_seat_limit() -%}
if(seat_tier = 'unassigned', NULL, monthly_credit_limit)
{%- endmacro %}
