"""Two tenants on one stand, with the same emails and the same connector sources.

The seed gives the second tenant twins of some demo persons. A twin has the email
and the source IDs of its original, but its own person ID and activity. Each
tenant must read only its own persons and its own numbers.
"""
