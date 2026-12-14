from __future__ import annotations

from unittest.mock import MagicMock
from uuid import UUID

from schedule_lock import instance_lock


def test_instance_lock_key_names_the_tenant_as_the_connectors_service_does() -> None:
    connection = MagicMock()
    cursor = connection.cursor.return_value.__enter__.return_value
    cursor.fetchall.return_value = [(1,)]
    with instance_lock(connection, UUID("11111111-1111-4111-8111-111111111111").bytes, "example", "main"):
        pass
    keys = [call.args[1][0] for call in cursor.execute.call_args_list]
    assert keys == ["11111111-1111-4111-8111-111111111111/example/main"] * 2, keys
