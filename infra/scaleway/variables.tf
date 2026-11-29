variable "project_id" {
  type        = string
  description = "Scaleway project id to deploy into."
}

variable "region" {
  type    = string
  default = "fr-par"
}

variable "image_repository" {
  type        = string
  default     = "ghcr.io/nicolaslecrique/myshelf"
  description = "Public image repository, published by CI on every green push to main. Point it at your fork's package to deploy your own build."
}

variable "image_tag" {
  type        = string
  description = "Image tag to deploy: a full commit sha CI has published (`just deploy` passes the current HEAD)."
}

# Login for /mcp, required. Checked here because a bad value would only show up
# as a container that never starts.
variable "auth_issuer" {
  type        = string
  description = "Issuer URL of the OAuth / OpenID Connect provider users log in with, exactly as in its tokens' `iss` claim (e.g. your WorkOS AuthKit domain, https://<name>.authkit.app)."

  validation {
    condition     = startswith(var.auth_issuer, "https://")
    error_message = "auth_issuer must be an https:// URL."
  }
}

variable "auth_jwks_uri" {
  type        = string
  description = "Where the provider publishes its public signing keys, as in its docs or its metadata's `jwks_uri` field (e.g. https://<name>.authkit.app/oauth2/jwks for WorkOS AuthKit)."

  validation {
    condition     = startswith(var.auth_jwks_uri, "https://")
    error_message = "auth_jwks_uri must be an https:// URL."
  }
}

variable "auth_resource" {
  type        = string
  description = "Public URL of /mcp (the `mcp_url` output, or your custom domain + /mcp), registered with the provider as the tokens' audience. Before the first deploy, when `mcp_url` is not known yet, any https:// URL (see README)."

  validation {
    condition     = startswith(var.auth_resource, "https://")
    error_message = "auth_resource must be an https:// URL."
  }
}
