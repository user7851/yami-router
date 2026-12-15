"""Start a local RouterLink Next instance for the lifetime of this CLI."""

from .cli_next import launch, main

__all__ = ["launch", "main"]


if __name__ == "__main__":
    main()
