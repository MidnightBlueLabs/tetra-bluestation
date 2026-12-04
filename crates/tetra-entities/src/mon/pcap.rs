//! Minimal classic-pcap writer carrying `TBSW` datagrams for the Wireshark dissector.
//!
//! Each datagram is wrapped in a synthetic Ethernet/IPv4/UDP frame to UDP port
//! [`PCAP_DEST_PORT`]. The BlueStation dissector registers on that port and heuristically on UDP,
//! so the file opens directly in Wireshark with the dissector installed.

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::net::Ipv4Addr;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

const PCAP_MAGIC_USEC: u32 = 0xA1B2_C3D4;
const PCAP_VERSION_MAJOR: u16 = 2;
const PCAP_VERSION_MINOR: u16 = 4;
const PCAP_SNAPLEN: u32 = 65535;
const LINKTYPE_ETHERNET: u32 = 1;

const ETHERTYPE_IPV4: u16 = 0x0800;
const IPPROTO_UDP: u8 = 17;
const ETH_HEADER_LEN: usize = 14;
const IPV4_HEADER_LEN: usize = 20;
const UDP_HEADER_LEN: usize = 8;

const SRC_MAC: [u8; 6] = [0x02, 0x42, 0x53, 0x54, 0x31, 0x01];
const DST_MAC: [u8; 6] = [0x02, 0x42, 0x53, 0x54, 0x31, 0x02];
const SRC_IP: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 2);
const DST_IP: Ipv4Addr = Ipv4Addr::new(127, 0, 0, 1);
const SRC_PORT: u16 = 62069;
/// UDP port the BlueStation dissector is registered on.
pub const PCAP_DEST_PORT: u16 = 42069;

/// Offset of the UDP payload within each written packet.
pub const PCAP_PAYLOAD_OFFSET: usize = ETH_HEADER_LEN + IPV4_HEADER_LEN + UDP_HEADER_LEN;

/// Writes UDP datagrams into a classic (microsecond) pcap stream.
pub struct PcapWriter<W: Write = BufWriter<File>> {
    writer: W,
    ip_id: u16,
}

impl PcapWriter {
    pub fn create(path: impl AsRef<Path>) -> io::Result<Self> {
        Self::new(BufWriter::new(File::create(path)?))
    }
}

impl<W: Write> PcapWriter<W> {
    /// Writes the pcap global header and returns the writer.
    pub fn new(mut writer: W) -> io::Result<Self> {
        writer.write_all(&PCAP_MAGIC_USEC.to_le_bytes())?;
        writer.write_all(&PCAP_VERSION_MAJOR.to_le_bytes())?;
        writer.write_all(&PCAP_VERSION_MINOR.to_le_bytes())?;
        writer.write_all(&0i32.to_le_bytes())?; // thiszone
        writer.write_all(&0u32.to_le_bytes())?; // sigfigs
        writer.write_all(&PCAP_SNAPLEN.to_le_bytes())?;
        writer.write_all(&LINKTYPE_ETHERNET.to_le_bytes())?;
        Ok(Self { writer, ip_id: 0 })
    }

    /// Writes one packet record carrying `payload` as a UDP datagram, timestamped `ts`.
    pub fn write_datagram(&mut self, payload: &[u8], ts: SystemTime) -> io::Result<()> {
        let packet = build_packet(payload, self.ip_id)?;
        self.ip_id = self.ip_id.wrapping_add(1);

        let since_epoch = ts.duration_since(UNIX_EPOCH).map_err(io::Error::other)?;
        let ts_sec = u32::try_from(since_epoch.as_secs()).map_err(io::Error::other)?;
        let len = packet.len() as u32;
        self.writer.write_all(&ts_sec.to_le_bytes())?;
        self.writer.write_all(&since_epoch.subsec_micros().to_le_bytes())?;
        self.writer.write_all(&len.to_le_bytes())?; // incl_len
        self.writer.write_all(&len.to_le_bytes())?; // orig_len
        self.writer.write_all(&packet)
    }

    pub fn flush(&mut self) -> io::Result<()> {
        self.writer.flush()
    }
}

fn build_packet(payload: &[u8], ip_id: u16) -> io::Result<Vec<u8>> {
    let too_large = || io::Error::new(io::ErrorKind::InvalidInput, "datagram too large for IPv4");
    let udp_len = u16::try_from(UDP_HEADER_LEN + payload.len()).map_err(|_| too_large())?;
    let ip_len = u16::try_from(IPV4_HEADER_LEN + udp_len as usize).map_err(|_| too_large())?;

    let mut packet = Vec::with_capacity(ETH_HEADER_LEN + ip_len as usize);
    packet.extend_from_slice(&DST_MAC);
    packet.extend_from_slice(&SRC_MAC);
    packet.extend_from_slice(&ETHERTYPE_IPV4.to_be_bytes());

    let mut ip = [0u8; IPV4_HEADER_LEN];
    ip[0] = 0x45; // IPv4, 5-word header
    ip[2..4].copy_from_slice(&ip_len.to_be_bytes());
    ip[4..6].copy_from_slice(&ip_id.to_be_bytes());
    ip[8] = 64; // TTL
    ip[9] = IPPROTO_UDP;
    ip[12..16].copy_from_slice(&SRC_IP.octets());
    ip[16..20].copy_from_slice(&DST_IP.octets());
    let checksum = ipv4_checksum(&ip);
    ip[10..12].copy_from_slice(&checksum.to_be_bytes());
    packet.extend_from_slice(&ip);

    packet.extend_from_slice(&SRC_PORT.to_be_bytes());
    packet.extend_from_slice(&PCAP_DEST_PORT.to_be_bytes());
    packet.extend_from_slice(&udp_len.to_be_bytes());
    packet.extend_from_slice(&0u16.to_be_bytes()); // UDP checksum is optional over IPv4
    packet.extend_from_slice(payload);
    Ok(packet)
}

fn ipv4_checksum(header: &[u8]) -> u16 {
    let mut sum: u32 = header.chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]]) as u32).sum();
    while sum >> 16 != 0 {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !(sum as u16)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn test_writes_header_and_framed_record() {
        let mut bytes = Vec::new();
        let mut writer = PcapWriter::new(&mut bytes).unwrap();
        let ts = UNIX_EPOCH + Duration::from_micros(1_700_000_000_123_456);
        writer.write_datagram(b"TBSWdata", ts).unwrap();
        writer.flush().unwrap();

        assert_eq!(&bytes[0..4], &PCAP_MAGIC_USEC.to_le_bytes());
        assert_eq!(&bytes[20..24], &LINKTYPE_ETHERNET.to_le_bytes());
        let rec = &bytes[24..];
        assert_eq!(u32::from_le_bytes(rec[0..4].try_into().unwrap()), 1_700_000_000);
        assert_eq!(u32::from_le_bytes(rec[4..8].try_into().unwrap()), 123_456);
        let incl_len = u32::from_le_bytes(rec[8..12].try_into().unwrap()) as usize;
        let packet = &rec[16..];
        assert_eq!(packet.len(), incl_len);
        assert_eq!(&packet[12..14], &ETHERTYPE_IPV4.to_be_bytes());
        assert_eq!(packet[23], IPPROTO_UDP);
        assert_eq!(
            ipv4_checksum(&packet[ETH_HEADER_LEN..ETH_HEADER_LEN + IPV4_HEADER_LEN]),
            0,
            "valid IPv4 checksum"
        );
        assert_eq!(&packet[36..38], &PCAP_DEST_PORT.to_be_bytes());
        assert_eq!(&packet[PCAP_PAYLOAD_OFFSET..], b"TBSWdata");
    }
}
