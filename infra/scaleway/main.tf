terraform {
  required_version = ">= 1.10" # use_lockfile below
  required_providers {
    scaleway = {
      source  = "scaleway/scaleway"
      version = "~> 2.92"
    }
  }

  # State lives in a Scaleway Object Storage bucket (S3-compatible), so any
  # machine or CI job with the API key sees the same state. Bucket names are
  # unique across Scaleway, so yours is passed at init (backend.tfbackend).
  # The S3 backend reads AWS_ACCESS_KEY_ID/AWS_SECRET_ACCESS_KEY: `just tf`
  # fills them from SCW_ACCESS_KEY/SCW_SECRET_KEY.
  backend "s3" {
    key          = "myshelf/terraform.tfstate"
    region       = "fr-par"
    endpoints    = { s3 = "https://s3.fr-par.scw.cloud" }
    use_lockfile = true # lock object next to the state: no concurrent applies

    # Skip checks that only make sense against AWS itself.
    skip_credentials_validation = true
    skip_region_validation      = true
    skip_requesting_account_id  = true
    skip_s3_checksum            = true
  }
}

# Credentials come from the environment, never from files:
#   export SCW_ACCESS_KEY=... SCW_SECRET_KEY=...
provider "scaleway" {
  project_id = var.project_id
  region     = var.region
}

# The database: a Serverless SQL Database, Scaleway's cheapest PostgreSQL. With
# min_cpu = 0 it scales to zero when idle, and is then billed for its storage
# only. Waking up takes a few seconds (see acquire_timeout_secs in
# myshelf.example.toml).
resource "scaleway_sdb_sql_database" "main" {
  name    = "myshelf"
  version = "18" # as compose.yaml (local, tests, CI). Changing it RECREATES the database (data lost).
  min_cpu = 0
  max_cpu = 1 # caps the cost, like the container's max_scale
}

# Serverless SQL Databases have no PostgreSQL users: the app logs in as an IAM
# application, with one of its API keys as password. IAM lives in the
# organization, found here from the project (no extra variable to set).
data "scaleway_account_project" "main" {
  project_id = var.project_id
}

resource "scaleway_iam_application" "database" {
  name            = "myshelf-database"
  description     = "The MyShelf container, logging in to its database."
  organization_id = data.scaleway_account_project.main.organization_id
}

resource "scaleway_iam_policy" "database" {
  name            = "myshelf-database"
  description     = "Lets the MyShelf container read and write its database."
  organization_id = data.scaleway_account_project.main.organization_id
  application_id  = scaleway_iam_application.database.id
  rule {
    project_ids          = [var.project_id]
    permission_set_names = ["ServerlessSQLDatabaseReadWrite"]
  }
}

resource "scaleway_iam_api_key" "database" {
  application_id = scaleway_iam_application.database.id
  description    = "Password of the MyShelf container for its database."
}

locals {
  # The endpoint is `postgres://<host>:5432/<db>?sslmode=require`: credentials
  # are added, and `require` (encrypted, but the server isn't checked) becomes
  # `verify-full`: the server's Let's Encrypt certificate is checked, which sqlx
  # does with its built-in root certificates.
  database_url = replace(
    replace(scaleway_sdb_sql_database.main.endpoint, "postgres://", format(
      "postgres://%s:%s@",
      scaleway_iam_application.database.id,
      scaleway_iam_api_key.database.secret_key,
    )),
    "sslmode=require",
    "sslmode=verify-full",
  )
}

resource "scaleway_container_namespace" "main" {
  name = "myshelf"
}

resource "scaleway_container" "main" {
  name                   = "myshelf"
  namespace_id           = scaleway_container_namespace.main.id
  image                  = "${var.image_repository}:${var.image_tag}"
  port                   = 8080 # matches MYSHELF_LISTEN_ADDRESS in the Dockerfile
  cpu_limit              = 70   # mVCPU; must pair with memory (table in provider docs)
  memory_limit_bytes     = 128 * 1024 * 1024
  min_scale              = 0 # scale to zero when idle
  max_scale              = 1 # caps cost if the public URL gets hammered
  privacy                = "public"
  https_connections_only = true

  # None are secrets: the auth URLs are public anyway.
  environment_variables = {
    # Accept any Host header. Scaleway's gateway already routes by hostname, so
    # only requests for this container's domain ever reach it; the app-level
    # check (DNS-rebinding protection for local servers) adds nothing here.
    MYSHELF_ALLOWED_HOSTS  = "[]"
    MYSHELF_AUTH__ISSUER   = var.auth_issuer
    MYSHELF_AUTH__JWKS_URI = var.auth_jwks_uri
    MYSHELF_AUTH__RESOURCE = var.auth_resource
  }

  # Encrypted by Scaleway, and hidden from the console and the API.
  secret_environment_variables = {
    MYSHELF_DATABASE__URL = local.database_url
  }

  liveness_probe {
    http {
      path = "/health"
    }
    failure_threshold = 3
    interval          = "30s"
    timeout           = "5s"
  }

  lifecycle {
    # `local.database_url` is built with `replace()`, which silently does
    # nothing if Scaleway changes its endpoint format: the container would get
    # a URL without credentials, or without the server check. Fail instead.
    precondition {
      condition = (
        startswith(local.database_url, "postgres://${scaleway_iam_application.database.id}:")
        && strcontains(local.database_url, "sslmode=verify-full")
      )
      error_message = "The database URL lacks credentials or sslmode=verify-full: the format of scaleway_sdb_sql_database's endpoint changed, update local.database_url."
    }
  }
}
