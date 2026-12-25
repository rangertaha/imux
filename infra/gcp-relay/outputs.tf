locals {
  addresses = {
    for name, relay in var.relays :
    name => "/ip4/${google_compute_address.relay[name].address}/udp/${var.port}/quic-v1/p2p/${relay.id}"
  }
}

output "relays" {
  description = "For `relays` in mesh.toml on the nodes behind NAT: the nearest, or several."
  value       = local.addresses
}

output "peer_addresses" {
  description = "For `addr` in mesh.toml on the nodes calling them, through each relay."
  value = {
    for name, id in var.peers :
    name => [for address in local.addresses : "${address}/p2p-circuit/p2p/${id}"]
  }
}

output "key_secrets" {
  description = "Secret each relay's key goes in."
  value       = { for name, secret in google_secret_manager_secret.node_key : name => secret.secret_id }
}
