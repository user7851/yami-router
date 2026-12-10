# Filesystem module

Provides filesystem tools through `@modelcontextprotocol/server-filesystem` over MCP stdio.

The default configuration grants access to the project directory (`.`). Narrow the allowed directory for deployments that do not need the whole project. Paths are resolved relative to the project configuration root by the agent.
