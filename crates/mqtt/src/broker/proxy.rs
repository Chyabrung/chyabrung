//! The address of a client behind a load balancer (PROXY protocol 1 and 2).

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};
use tokio::io::{AsyncRead, AsyncReadExt};

const SIGNATURE: &[u8; 12] = b"\r\n\r\n\0\r\nQUIT\n";

/// Read the header that the balancer puts before the first byte of the client.
/// `None`: the balancer speaks for itself, such as for a health check.
pub(crate) async fn client_ip(from: &mut (impl AsyncRead + Unpin)) -> std::io::Result<Option<IpAddr>> {
    let wrong = || std::io::Error::other("the load balancer did not send a PROXY header");
    let mut start = [0u8; 12];
    from.read_exact(&mut start).await?;
    if &start == SIGNATURE {
        let mut head = [0u8; 4];
        from.read_exact(&mut head).await?;
        let mut data = vec![0u8; usize::from(u16::from_be_bytes([head[2], head[3]]))];
        from.read_exact(&mut data).await?;
        return match (head[0], head[1] >> 4) {
            (0x20, _) => Ok(None),
            (0x21, 1) if data.len() >= 12 => Ok(<[u8; 4]>::try_from(&data[..4]).ok().map(|ip| Ipv4Addr::from(ip).into())),
            (0x21, 2) if data.len() >= 36 => Ok(<[u8; 16]>::try_from(&data[..16]).ok().map(|ip| Ipv6Addr::from(ip).into())),
            (0x21, 0) => Ok(None),
            _ => Err(wrong()),
        };
    }
    if !start.starts_with(b"PROXY ") {
        return Err(wrong());
    }
    let mut line = start.to_vec();
    while !line.ends_with(b"\r\n") {
        if line.len() > 107 {
            return Err(wrong());
        }
        line.push(from.read_u8().await?);
    }
    let line = String::from_utf8(line).map_err(|_| wrong())?;
    let parts: Vec<&str> = line.split_whitespace().collect();
    match parts[..] {
        ["PROXY", "UNKNOWN", ..] => Ok(None),
        ["PROXY", "TCP4" | "TCP6", ip, _, _, _] => ip.parse().map(Some).map_err(|_| wrong()),
        _ => Err(wrong()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    async fn read(bytes: &[u8]) -> (std::io::Result<Option<IpAddr>>, String) {
        let mut from = bytes;
        let ip = client_ip(&mut from).await;
        (ip, String::from_utf8_lossy(from).into_owned())
    }

    #[tokio::test]
    async fn reads_both_versions_and_nothing_more() {
        let (ip, rest) = read(b"PROXY TCP4 1.2.3.4 5.6.7.8 9 10\r\nrest").await;
        assert_eq!((ip.unwrap().unwrap().to_string(), rest.as_str()), ("1.2.3.4".into(), "rest"));
        assert_eq!(read(b"PROXY UNKNOWN\r\nx").await.0.unwrap(), None);
        let two = [&SIGNATURE[..], &[0x21, 0x11, 0, 12, 1, 2, 3, 4, 5, 6, 7, 8, 0, 9, 0, 10], b"rest"].concat();
        let (ip, rest) = read(&two).await;
        assert_eq!((ip.unwrap().unwrap().to_string(), rest.as_str()), ("1.2.3.4".into(), "rest"));
        assert!(read(b"\x10\x20\0\x04MQTT\x05\x02\0\x3c\0\0\0").await.0.is_err(), "a client that goes around the balancer");
        assert!(read(&[b"PROXY ".to_vec(), vec![b'x'; 200]].concat()).await.0.is_err());
    }
}
