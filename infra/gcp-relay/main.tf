locals {
  # Every resource of a relay's own is named after it: imux-relay-eu.
  names = { for name, relay in var.relays : name => "${var.name}-${name}" }
}

resource "google_project_service" "needed" {
  for_each = toset([
    "compute.googleapis.com",
    "iap.googleapis.com",
    "secretmanager.googleapis.com",
  ])

  service            = each.key
  disable_on_destroy = false
}

# A network for each relay, holding nothing else: no relay reaches another
# or anything of the project's by a private address.
resource "google_compute_network" "relay" {
  for_each = var.relays

  name                    = local.names[each.key]
  auto_create_subnetworks = false

  depends_on = [google_project_service.needed]
}

resource "google_compute_subnetwork" "relay" {
  for_each = var.relays

  name          = local.names[each.key]
  network       = google_compute_network.relay[each.key].id
  region        = each.value.region
  ip_cidr_range = "10.77.0.0/29"
}

resource "google_compute_firewall" "mesh" {
  for_each = var.relays

  name          = "${local.names[each.key]}-mesh"
  network       = google_compute_network.relay[each.key].id
  source_ranges = ["0.0.0.0/0"]

  allow {
    protocol = "udp"
    ports    = [var.port]
  }

  allow {
    protocol = "tcp"
    ports    = [var.port, 443]
  }
}

# SSH only through Google's tunnel (gcloud compute ssh --tunnel-through-iap).
resource "google_compute_firewall" "ssh" {
  for_each = var.relays

  name          = "${local.names[each.key]}-ssh"
  network       = google_compute_network.relay[each.key].id
  source_ranges = ["35.235.240.0/20"]

  allow {
    protocol = "tcp"
    ports    = ["22"]
  }
}

# Kept when the server is replaced: the nodes know the relay by it.
resource "google_compute_address" "relay" {
  for_each = var.relays

  name   = local.names[each.key]
  region = each.value.region

  depends_on = [google_project_service.needed]
}

resource "google_service_account" "relay" {
  for_each = var.relays

  account_id   = local.names[each.key]
  display_name = "imux relay ${each.key}"
}

# The keys themselves are added with gcloud, so they never land in the state.
resource "google_secret_manager_secret" "node_key" {
  for_each = var.relays

  secret_id = "${local.names[each.key]}-node-key"

  replication {
    auto {}
  }

  depends_on = [google_project_service.needed]
}

# Each server reads its own key, no other's.
resource "google_secret_manager_secret_iam_member" "relay_reads_key" {
  for_each = var.relays

  secret_id = google_secret_manager_secret.node_key[each.key].id
  role      = "roles/secretmanager.secretAccessor"
  member    = google_service_account.relay[each.key].member
}

# The newest image Packer made (image/): one built since replaces the servers.
data "google_compute_image" "relay" {
  count = var.imux == null ? 1 : 0

  project = coalesce(var.image_project, var.project_id)
  family  = "imux-relay"
}

resource "google_compute_instance" "relay" {
  for_each = var.relays

  name                      = local.names[each.key]
  machine_type              = each.value.machine_type
  zone                      = coalesce(each.value.zone, "${each.value.region}-b")
  allow_stopping_for_update = true

  boot_disk {
    initialize_params {
      image = var.imux == null ? data.google_compute_image.relay[0].self_link : "debian-cloud/debian-13"
      size  = 10
      type  = "pd-standard"
    }
  }

  network_interface {
    subnetwork = google_compute_subnetwork.relay[each.key].id

    access_config {
      nat_ip = google_compute_address.relay[each.key].address
    }
  }

  service_account {
    email  = google_service_account.relay[each.key].email
    scopes = ["cloud-platform"]
  }

  shielded_instance_config {
    enable_secure_boot = true
  }

  metadata = {
    enable-oslogin = "TRUE"
  }

  # A change here replaces the server, which holds nothing of its own.
  metadata_startup_script = templatefile("${path.module}/startup.sh.tftpl", {
    key_secret  = google_secret_manager_secret.node_key[each.key].secret_id
    key_version = each.value.key_version
    imux        = var.imux
    unit        = var.imux == null ? "" : filebase64("${path.module}/image/salt/imux/imux-relay.service")
    mesh_toml = base64encode(templatefile("${path.module}/mesh.toml.tftpl", {
      port    = var.port
      peers   = var.peers
      ca_root = var.ca_root
    }))
  })

  lifecycle {
    precondition {
      condition     = var.ca_root != null || length(var.peers) > 0
      error_message = "The relays would serve no one: give ca_root, or peers."
    }
  }

  depends_on = [google_secret_manager_secret_iam_member.relay_reads_key]
}
