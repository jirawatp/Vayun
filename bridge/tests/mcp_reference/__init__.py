"""Pre-migration MCP server used only by contract tests and offline comparisons.

The installed app speaks MCP in Rust. These fixtures exercise the original
Python contracts without shipping a second server or a runtime fallback.
"""
