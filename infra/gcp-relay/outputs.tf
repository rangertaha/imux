output "relays" {
  description = "For `relays` in mesh.toml: each relay's addresses, UDP first, then TCP where UDP is blocked."
  value = {
    for name, relay in var.relays : name => [
      for way in ["udp/${var.port}/quic-v1", "tcp/443"] :
      "/ip4/${google_compute_address.relay[name].address}/${way}/p2p/${relay.id}"
    ]
  }
}

output "key_secrets" {
  description = "Secret each relay's key goes in."
  value       = { for name, secret in google_secret_manager_secret.node_key : name => secret.secret_id }
}
