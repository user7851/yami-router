"""Alternate Next entry point for the persistent history worker."""

from .context import APPEND, LOAD, main, serve

__all__ = ["APPEND", "LOAD", "main", "serve"]


if __name__ == "__main__":
    main()
