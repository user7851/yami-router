"""Application messages for the local deterministic first-turn demo."""

from uuid import UUID


READY = "first_turn.ready"
REQUEST = "first_turn.request"
DELTA = "first_turn.delta"
DONE = "first_turn.done"
ERROR = "first_turn.error"
RESPONSES = (READY, DELTA, DONE, ERROR)
MAX_TEXT = 4096  # Even escaped Unicode fits inside the router's JSON limit.
DEMO_TOOL = "uppercase"


def valid_turn_id(value):
    if not isinstance(value, str) or len(value) != 32:
        return False
    try:
        return UUID(hex=value).hex == value
    except ValueError:
        return False
