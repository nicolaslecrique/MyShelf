output "mcp_url" {
  value       = "${scaleway_container.main.public_endpoint}/mcp"
  description = "MCP endpoint (needs login)."
}
