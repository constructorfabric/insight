use super::may_write_data;

#[test]
fn only_a_personal_token_without_the_data_write_scope_may_not_write_data() {
    let cases = [
        ("user", "", true),
        ("service", "", true),
        ("api_token", "v3:api v3:data-write", true),
        ("api_token", "v3:data-write", true),
        ("api_token", "v3:api v3:mcp", false),
        ("api_token", "v3:data-writer", false),
        ("api_token", "", false),
    ];

    for (sub_type, scope, expected) in cases {
        assert_eq!(
            may_write_data(sub_type, scope.split_whitespace()),
            expected,
            "sub_type={sub_type} scope={scope:?}"
        );
    }
}
