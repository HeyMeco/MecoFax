//! Minimal STUN binding client (RFC 5389) to learn the public (server-reflexive) address
//! of a UDP socket.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::time::Duration;
use tokio::net::UdpSocket;

const MAGIC: u32 = 0x2112_A442;
const BINDING_REQUEST: u16 = 0x0001;
const BINDING_SUCCESS: u16 = 0x0101;
const ATTR_MAPPED_ADDRESS: u16 = 0x0001;
const ATTR_XOR_MAPPED_ADDRESS: u16 = 0x0020;
const ATTR_XOR_MAPPED_ADDRESS_OLD: u16 = 0x8020;

/// Build a binding request with the given transaction id.
pub fn binding_request(txid: &[u8; 12]) -> Vec<u8> {
    let mut b = Vec::with_capacity(20);
    b.extend_from_slice(&BINDING_REQUEST.to_be_bytes());
    b.extend_from_slice(&0u16.to_be_bytes());
    b.extend_from_slice(&MAGIC.to_be_bytes());
    b.extend_from_slice(txid);
    b
}

/// Parse a binding success response for `txid`; returns the mapped address.
pub fn parse_binding_response(b: &[u8], txid: &[u8; 12]) -> Option<SocketAddr> {
    if b.len() < 20 || b[0] & 0xC0 != 0 {
        return None;
    }
    let ty = u16::from_be_bytes([b[0], b[1]]);
    let len = u16::from_be_bytes([b[2], b[3]]) as usize;
    if ty != BINDING_SUCCESS
        || u32::from_be_bytes([b[4], b[5], b[6], b[7]]) != MAGIC
        || &b[8..20] != txid
    {
        return None;
    }
    let body = b.get(20..20 + len)?;
    let mut p = 0;
    let mut mapped = None;
    while p + 4 <= body.len() {
        let at = u16::from_be_bytes([body[p], body[p + 1]]);
        let al = u16::from_be_bytes([body[p + 2], body[p + 3]]) as usize;
        let v = body.get(p + 4..p + 4 + al)?;
        match at {
            ATTR_XOR_MAPPED_ADDRESS | ATTR_XOR_MAPPED_ADDRESS_OLD => {
                if let Some(a) = parse_addr(v, true, &b[4..20]) {
                    return Some(a);
                }
            }
            ATTR_MAPPED_ADDRESS => mapped = parse_addr(v, false, &b[4..20]),
            _ => {}
        }
        p += 4 + al.div_ceil(4) * 4;
    }
    mapped
}

fn parse_addr(v: &[u8], xor: bool, cookie_txid: &[u8]) -> Option<SocketAddr> {
    if v.len() < 4 {
        return None;
    }
    let family = v[1];
    let mut port = u16::from_be_bytes([v[2], v[3]]);
    if xor {
        port ^= (MAGIC >> 16) as u16;
    }
    match family {
        0x01 => {
            let mut a: [u8; 4] = v.get(4..8)?.try_into().ok()?;
            if xor {
                for (x, k) in a.iter_mut().zip(&cookie_txid[..4]) {
                    *x ^= k;
                }
            }
            Some(SocketAddr::new(IpAddr::V4(Ipv4Addr::from(a)), port))
        }
        0x02 => {
            let mut a: [u8; 16] = v.get(4..20)?.try_into().ok()?;
            if xor {
                for (x, k) in a.iter_mut().zip(cookie_txid) {
                    *x ^= k;
                }
            }
            Some(SocketAddr::new(IpAddr::V6(Ipv6Addr::from(a)), port))
        }
        _ => None,
    }
}

/// Resolve "host:port" (port defaults to 3478).
pub async fn resolve_server(server: &str) -> Option<SocketAddr> {
    let s = if server
        .rsplit_once(':')
        .is_some_and(|(_, p)| p.parse::<u16>().is_ok())
    {
        server.to_string()
    } else {
        format!("{server}:3478")
    };
    tokio::net::lookup_host(s).await.ok()?.find(|a| a.is_ipv4())
}

/// Query the server-reflexive address of `socket` (retransmits RFC 5389 style, ~1.5 s
/// total). Must be called before anything else reads from the socket.
pub async fn query(socket: &UdpSocket, server: SocketAddr) -> Option<SocketAddr> {
    let txid: [u8; 12] = rand::random();
    let req = binding_request(&txid);
    let mut buf = [0u8; 576];
    for rto in [250u64, 500, 750] {
        socket.send_to(&req, server).await.ok()?;
        let deadline = tokio::time::Instant::now() + Duration::from_millis(rto);
        loop {
            match tokio::time::timeout_at(deadline, socket.recv_from(&mut buf)).await {
                Ok(Ok((n, from))) => {
                    if from == server
                        && let Some(a) = parse_binding_response(&buf[..n], &txid)
                    {
                        return Some(a);
                    }
                }
                Ok(Err(_)) => break,
                Err(_) => break,
            }
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rfc5769_style_vectors() {
        // Response with XOR-MAPPED-ADDRESS 192.0.2.1:32853 (RFC 5769 2.2)
        let txid = [
            0xb7, 0xe7, 0xa7, 0x01, 0xbc, 0x34, 0xd6, 0x86, 0xfa, 0x87, 0xdf, 0xae,
        ];
        let mut r = vec![0x01, 0x01, 0x00, 0x0c, 0x21, 0x12, 0xa4, 0x42];
        r.extend_from_slice(&txid);
        r.extend_from_slice(&[
            0x00, 0x20, 0x00, 0x08, 0x00, 0x01, 0xa1, 0x47, 0xe1, 0x12, 0xa6, 0x43,
        ]);
        assert_eq!(
            parse_binding_response(&r, &txid),
            Some("192.0.2.1:32853".parse().unwrap())
        );
        // wrong txid
        assert_eq!(parse_binding_response(&r, &[0; 12]), None);
        let q = binding_request(&txid);
        assert_eq!(&q[..8], &[0x00, 0x01, 0x00, 0x00, 0x21, 0x12, 0xa4, 0x42]);
    }

    #[tokio::test]
    async fn query_against_local_server() {
        let server = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let saddr = server.local_addr().unwrap();
        tokio::spawn(async move {
            let mut b = [0u8; 100];
            let (n, from) = server.recv_from(&mut b).await.unwrap();
            assert_eq!(n, 20);
            let mut r = vec![0x01, 0x01, 0x00, 0x0c];
            r.extend_from_slice(&b[4..20]);
            let port = from.port() ^ 0x2112;
            let ip = match from.ip() {
                IpAddr::V4(v) => v.octets(),
                _ => unreachable!(),
            };
            r.extend_from_slice(&[0x00, 0x20, 0x00, 0x08, 0x00, 0x01]);
            r.extend_from_slice(&port.to_be_bytes());
            for (i, o) in ip.iter().enumerate() {
                r.push(o ^ [0x21, 0x12, 0xa4, 0x42][i]);
            }
            server.send_to(&r, from).await.unwrap();
        });
        let s = UdpSocket::bind("127.0.0.1:0").await.unwrap();
        let me = s.local_addr().unwrap();
        assert_eq!(query(&s, saddr).await, Some(me));
    }
}
