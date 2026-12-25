variable "project_id" {
  description = "Google Cloud project to deploy in."
  type        = string
}

variable "name" {
  description = "Prefix of everything's name."
  type        = string
  default     = "imux-relay"

  validation {
    condition     = can(regex("^[a-z][a-z0-9-]{2,14}[a-z0-9]$", var.name))
    error_message = "4 to 16 lowercase letters, digits and dashes, a letter first."
  }
}

variable "relays" {
  description = "The relays, by a short name. Each has a key of its own: id is its peer ID, key_version the version of its secret."
  type = map(object({
    region       = string
    id           = string
    zone         = optional(string) # REGION-b when not given: every region has one
    machine_type = optional(string, "e2-micro")
    key_version  = optional(string, "1")
  }))

  validation {
    condition = length(var.relays) > 0 && alltrue([
      for name, relay in var.relays : can(regex("^[a-z0-9]([a-z0-9-]{0,10}[a-z0-9])?$", name))
    ])
    error_message = "At least one relay, each named with up to 12 lowercase letters, digits and dashes."
  }

  validation {
    condition = alltrue([
      for relay in var.relays : can(regex("^[1-9A-HJ-NP-Za-km-z]{40,60}$", relay.id))
    ])
    error_message = "A relay's id is a peer ID, like 12D3KooW…"
  }

  validation {
    condition     = length(distinct([for relay in var.relays : relay.id])) == length(var.relays)
    error_message = "Two relays have the same id: make a key for each."
  }

  validation {
    condition = alltrue([
      for relay in var.relays : relay.zone == null ? true : startswith(relay.zone, "${relay.region}-")
    ])
    error_message = "A relay's zone is not in its region."
  }
}

variable "image_project" {
  description = "Project the image is in, when it is another."
  type        = string
  default     = null
}

variable "imux" {
  description = "A release's archive of imux, and its SHA-256, put on a plain Debian 13 in place of the image."
  type = object({
    url    = string
    sha256 = string
  })
  default = null

  validation {
    condition     = var.imux == null ? true : can(regex("^https://[^\\s'\"]+\\.tar\\.gz$", var.imux.url)) && can(regex("^[0-9a-f]{64}$", var.imux.sha256))
    error_message = "An https:// address of a .tar.gz, and 64 hexadecimal digits."
  }
}

variable "port" {
  description = "Port it listens on, UDP and TCP. TCP 443 is always open too, for networks that let nothing else out."
  type        = number
  default     = 4001

  validation {
    condition     = var.port > 0 && var.port < 65536 && var.port != 443
    error_message = "A port from 1 to 65535, and not 443, which is open already."
  }
}

variable "ca_root" {
  description = "Root key of your mesh's CA (../local/setup.sh prints it): the relays serve every node it certified."
  type        = string
  default     = null

  validation {
    condition     = var.ca_root == null ? true : can(regex("^(ecdsa|ed25519):[A-Za-z0-9+/=]+$", var.ca_root))
    error_message = "A root key looks like ecdsa:CAMS…"
  }
}

variable "peers" {
  description = "Nodes served by their peer ID, with no certificate: name = peer ID."
  type        = map(string)
  default     = {}

  validation {
    condition = alltrue([
      for name, id in var.peers :
      can(regex("^[A-Za-z0-9_-]+$", name)) && can(regex("^[1-9A-HJ-NP-Za-km-z]{40,60}$", id))
    ])
    error_message = "Names of letters, digits, - and _, each with its peer ID."
  }
}
