"""Run the deterministic first-turn demo worker under yami-router."""

import asyncio

from ._first_turn_model import model_args, response
from .first_turn_model_next import main, serve

__all__ = ["main", "response", "serve"]


if __name__ == "__main__":
    asyncio.run(main(**model_args(__doc__)))
