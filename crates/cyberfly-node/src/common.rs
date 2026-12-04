use std::net::SocketAddr;

use anyhow::{Result, anyhow};
use iroh::{EndpointAddr, EndpointId, TransportAddr};
use iroh_blobs::ticket::BlobTicket;
use iroh_tickets::endpoint::EndpointTicket;

/// Gossip topic for replicated Cyberfly key-value data updates.
pub const DATA_TOPIC: &[u8; 32] = b"decentralized-db-data-v1-iroh!!!";

/// Gossip topic for CRDT / signed-operation sync requests and responses.
pub const SYNC_TOPIC: &[u8; 32] = b"decentralized-db-sync-v1-iroh!!!";

/// Parse an `EndpointTicket`, `BlobTicket` (extracting provider addr), `node_id@ip:port`, or raw `EndpointId`.
pub fn parse_dial_target(raw: &str) -> Result<EndpointAddr> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(anyhow!("peer target cannot be empty"));
    }
    if let Ok(ticket) = trimmed.parse::<EndpointTicket>() {
        return Ok(ticket.endpoint_addr().clone());
    }
    if let Ok(blob_ticket) = trimmed.parse::<BlobTicket>() {
        return Ok(blob_ticket.addr().clone());
    }
    if let Some((id_part, addr_part)) = trimmed.split_once('@') {
        let peer_id: EndpointId = id_part
            .trim()
            .parse()
            .map_err(|e| anyhow!("invalid peer EndpointId: {e}"))?;
        let sock: SocketAddr = addr_part
            .trim()
            .parse()
            .map_err(|e| anyhow!("invalid peer socket address: {e}"))?;
        return Ok(EndpointAddr::from_parts(peer_id, vec![TransportAddr::Ip(sock)]));
    }
    let peer_id: EndpointId = trimmed
        .parse()
        .map_err(|_| anyhow!("expected EndpointTicket, BlobTicket, peer@ip:port, or EndpointId"))?;
    Ok(EndpointAddr::new(peer_id))
}
