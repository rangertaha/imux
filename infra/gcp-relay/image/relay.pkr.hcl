packer {
  required_plugins {
    googlecompute = {
      source  = "github.com/hashicorp/googlecompute"
      version = "~> 1.1"
    }
  }
}

variable "project_id" {
  type        = string
  description = "Google Cloud project the image is built and kept in."
}

variable "imux_binary" {
  type        = string
  description = "Path to a Linux x86_64 imux that runs on Debian 13."
}

variable "zone" {
  type        = string
  description = "Where the server that makes the image runs, for some minutes."
  default     = "us-central1-b"
}

variable "network" {
  type        = string
  description = "Network it runs in: one that lets SSH in."
  default     = "default"
}

variable "salt_version" {
  type    = string
  default = "3008"
}

locals {
  built = formatdate("YYYYMMDD-hhmmss", timestamp())
}

source "googlecompute" "relay" {
  project_id          = var.project_id
  zone                = var.zone
  network             = var.network
  machine_type        = "e2-small"
  source_image_family = "debian-13"
  ssh_username        = "packer"
  disk_size           = 10
  disk_type           = "pd-standard"

  image_name        = "imux-relay-${local.built}"
  image_family      = "imux-relay"
  image_description = "imux as a mesh relay. No key in it: each server fetches its own."
}

build {
  sources = ["source.googlecompute.relay"]

  provisioner "shell" {
    inline = ["mkdir -p /tmp/salt"]
  }

  provisioner "file" {
    source      = "${path.root}/salt/"
    destination = "/tmp/salt"
  }

  provisioner "file" {
    source      = var.imux_binary
    destination = "/tmp/salt/imux/imux"
  }

  # Salt is only for the build: gone from the image again.
  provisioner "shell" {
    execute_command = "chmod +x {{ .Path }}; sudo env {{ .Vars }} {{ .Path }}"
    env             = { SALT_VERSION = var.salt_version }
    script          = "${path.root}/salt.sh"
  }
}
