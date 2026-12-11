# Filesystem module

Provides filesystem tools through `@modelcontextprotocol/server-filesystem` over MCP stdio. The module is declared in `project/modules.json`; its launch settings are in `config.json`.

The bundled config uses `.` as the allowed directory. The agent resolves the module's `config_file` and default working directory relative to the project root. The filesystem server resolves its allowed-directory argument according to its own working-directory behavior; check both the configured `cwd` and the argument when changing the workspace it exposes.
