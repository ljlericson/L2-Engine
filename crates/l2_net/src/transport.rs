use std::{
    io,
    net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs, UdpSocket},
};

/// Carries packets from one address to another. Some may get lost, arrive twice, or in a
/// different order.
pub trait Transport: Send {
    fn send(&mut self, to: SocketAddr, packet: &[u8]);

    /// The next packet that has arrived, and who sent it. Does not wait.
    fn receive(&mut self) -> Option<(SocketAddr, Vec<u8>)>;
}

/// Packets of the internet.
pub struct Udp {
    socket: UdpSocket,
    buffer: Box<[u8]>,
}

impl Udp {
    /// Others can send packets to this port. 0 is any that is free.
    pub fn new(port: u16) -> io::Result<Self> {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, port))?;
        socket.set_nonblocking(true)?;
        // To search the local network.
        socket.set_broadcast(true)?;
        Ok(Self {
            socket,
            buffer: vec![0; 2048].into(),
        })
    }

    pub fn port(&self) -> io::Result<u16> {
        Ok(self.socket.local_addr()?.port())
    }
}

impl Transport for Udp {
    fn send(&mut self, to: SocketAddr, packet: &[u8]) {
        // Whoever sends has to expect that packets get lost anyway.
        if let Err(error) = self.socket.send_to(packet, to) {
            log::debug!("could not send a packet to {to}: {error}");
        }
    }

    fn receive(&mut self) -> Option<(SocketAddr, Vec<u8>)> {
        // Windows reports here that an earlier packet could not be delivered.
        for _ in 0..16 {
            match self.socket.recv_from(&mut self.buffer) {
                Ok((length, from)) => return Some((from, self.buffer[..length].to_vec())),
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => return None,
                Err(error) => log::debug!("could not receive a packet: {error}"),
            }
        }
        None
    }
}

/// Finds the address that belongs to what a player has written, such as `192.168.1.7`,
/// `example.com` or `example.com:4000`. This can take seconds, so do it on another thread.
pub fn resolve(text: &str, usual_port: u16) -> io::Result<SocketAddr> {
    let text = text.trim();
    let has_port = text
        .rsplit_once(':')
        .is_some_and(|(_, port)| port.parse::<u16>().is_ok());
    let addresses = match has_port {
        true => text.to_socket_addrs()?,
        false => (text, usual_port).to_socket_addrs()?,
    };
    let mut addresses = addresses.filter(SocketAddr::is_ipv4);
    let nothing = || io::Error::new(io::ErrorKind::NotFound, "there is no IPv4 address");
    addresses.next().ok_or_else(nothing)
}

/// The address of this computer in the local network, if it is connected to one. Others who
/// are not in there cannot use it.
pub fn own_address() -> Option<Ipv4Addr> {
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // This sends nothing. It only decides which way packets would take to an address that is
    // reserved for examples.
    socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).ok()?;
    match socket.local_addr().ok()?.ip() {
        IpAddr::V4(address) if !address.is_unspecified() => Some(address),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn addresses_can_have_a_port() {
        let resolve = |text| resolve(text, 4000).map(|address| address.to_string());
        assert_eq!(resolve(" 10.0.0.1 ").unwrap(), "10.0.0.1:4000");
        assert_eq!(resolve("10.0.0.1:77").unwrap(), "10.0.0.1:77");
        assert!(resolve("").is_err());
        assert!(resolve("10.0.0.1:99999").is_err());
    }

    #[test]
    fn the_own_address_can_be_used() {
        // Not every computer is connected to something.
        if let Some(address) = own_address() {
            assert!(UdpSocket::bind((address, 0)).is_ok());
        }
    }

    #[test]
    fn packets_go_through_the_real_network() {
        let (mut a, mut b) = (Udp::new(0).unwrap(), Udp::new(0).unwrap());
        assert_eq!(a.receive(), None);
        let to = SocketAddr::from((Ipv4Addr::LOCALHOST, a.port().unwrap()));
        b.send(to, b"hello");
        let packet = (0..200).find_map(|_| {
            std::thread::sleep(std::time::Duration::from_millis(5));
            a.receive()
        });
        let (from, packet) = packet.unwrap();
        assert_eq!(packet, b"hello");
        assert_eq!(from.port(), b.port().unwrap());
    }
}
