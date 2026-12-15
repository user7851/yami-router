"""Alternate Next entry point for the local MCP worker."""

from .tools import CATALOG, INVOKE, main, read_catalog, serve

__all__ = ["CATALOG", "INVOKE", "main", "read_catalog", "serve"]


if __name__ == "__main__":
    main()
