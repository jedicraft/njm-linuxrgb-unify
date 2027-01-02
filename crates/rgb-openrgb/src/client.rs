use crate::error::{OpenRgbError, Result};
use crate::protocol::{
    encode_update_leds, encode_update_mode, encode_update_zone_leds, parse_controller_data, Packet,
    CLIENT_PROTOCOL, HEADER_LEN, PKT_REQUEST_CONTROLLER_COUNT, PKT_REQUEST_CONTROLLER_DATA,
    PKT_REQUEST_PROTOCOL_VERSION, PKT_SET_CLIENT_NAME, PKT_SET_CUSTOM_MODE, PKT_UPDATE_LEDS,
    PKT_UPDATE_MODE, PKT_UPDATE_ZONE_LEDS,
};
use crate::protocol::{OpenRgbController, OpenRgbMode};
use rgb_core::color::Rgb;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream, ToSocketAddrs};
use std::time::Duration;

/// Synchronous OpenRGB SDK client (protocol v5, compatible with OpenRGB 1.0rc2).
pub struct OpenRgbClient {
    stream: TcpStream,
    protocol: u32,
}

impl OpenRgbClient {
    pub fn connect(addr: impl ToSocketAddrs) -> Result<Self> {
        let addrs: Vec<SocketAddr> = addr.to_socket_addrs()?.collect();
        if addrs.is_empty() {
            return Err(OpenRgbError::Protocol(
                "OpenRGB address did not resolve".into(),
            ));
        }
        if addrs.iter().any(|addr| !addr.ip().is_loopback()) {
            return Err(OpenRgbError::Protocol(
                "refusing non-loopback OpenRGB address".into(),
            ));
        }
        let stream = TcpStream::connect(addrs.as_slice())?;
        stream.set_read_timeout(Some(Duration::from_secs(5)))?;
        stream.set_write_timeout(Some(Duration::from_secs(5)))?;
        stream.set_nodelay(true)?;
        let mut client = Self {
            stream,
            protocol: 0,
        };
        client.handshake()?;
        Ok(client)
    }

    pub fn connect_with_reason(addr: impl ToSocketAddrs) -> std::result::Result<Self, String> {
        Self::connect(addr).map_err(|err| err.to_string())
    }

    pub fn protocol(&self) -> u32 {
        self.protocol
    }

    fn handshake(&mut self) -> Result<()> {
        self.write_packet(&Packet::new(
            0,
            PKT_REQUEST_PROTOCOL_VERSION,
            CLIENT_PROTOCOL.to_le_bytes().to_vec(),
        ))?;
        let response = self.read_packet()?;
        let server_version = if response.payload.len() >= 4 {
            u32::from_le_bytes(response.payload[0..4].try_into().unwrap())
        } else {
            0
        };
        // OpenRGB 1.0rc2 reports protocol 5. Negotiate the highest version both
        // sides support; never assume a newer layout than the server sent.
        self.protocol = server_version.min(CLIENT_PROTOCOL);
        let mut name = b"rgb-master".to_vec();
        name.push(0);
        self.write_packet(&Packet::new(0, PKT_SET_CLIENT_NAME, name))?;
        Ok(())
    }

    pub fn controller_count(&mut self) -> Result<u32> {
        self.write_packet(&Packet::new(0, PKT_REQUEST_CONTROLLER_COUNT, Vec::new()))?;
        let response = self.read_packet()?;
        if response.payload.len() < 4 {
            return Err(OpenRgbError::Protocol("controller count too short".into()));
        }
        let count = u32::from_le_bytes(response.payload[0..4].try_into().unwrap());
        if count > crate::protocol::MAX_CONTROLLERS {
            return Err(OpenRgbError::Protocol(format!(
                "controller count {count} exceeds limit"
            )));
        }
        Ok(count)
    }

    pub fn controller_data(&mut self, index: u32) -> Result<OpenRgbController> {
        let payload = if self.protocol >= 1 {
            self.protocol.to_le_bytes().to_vec()
        } else {
            Vec::new()
        };
        self.write_packet(&Packet::new(index, PKT_REQUEST_CONTROLLER_DATA, payload))?;
        let response = self.read_packet()?;
        parse_controller_data(index, &response.payload, self.protocol)
    }

    pub fn list_controllers(&mut self) -> Result<Vec<OpenRgbController>> {
        let count = self.controller_count()?;
        let mut controllers = Vec::new();
        for index in 0..count {
            controllers.push(self.controller_data(index)?);
        }
        Ok(controllers)
    }

    pub fn set_custom_mode(&mut self, device: u32) -> Result<()> {
        self.write_packet(&Packet::new(device, PKT_SET_CUSTOM_MODE, Vec::new()))
    }

    pub fn update_mode(&mut self, device: u32, mode_idx: i32, mode: &OpenRgbMode) -> Result<()> {
        let payload = encode_update_mode(mode_idx, mode, self.protocol);
        self.write_packet(&Packet::new(device, PKT_UPDATE_MODE, payload))
    }

    pub fn update_leds(&mut self, device: u32, colors: &[Rgb]) -> Result<()> {
        self.write_packet(&Packet::new(
            device,
            PKT_UPDATE_LEDS,
            encode_update_leds(colors),
        ))
    }

    pub fn update_zone_leds(&mut self, device: u32, zone: u32, colors: &[Rgb]) -> Result<()> {
        self.write_packet(&Packet::new(
            device,
            PKT_UPDATE_ZONE_LEDS,
            encode_update_zone_leds(zone, colors),
        ))
    }

    fn write_packet(&mut self, packet: &Packet) -> Result<()> {
        self.stream.write_all(&packet.encode())?;
        self.stream.flush()?;
        Ok(())
    }

    fn read_packet(&mut self) -> Result<Packet> {
        loop {
            let mut header_buf = [0u8; HEADER_LEN];
            self.stream.read_exact(&mut header_buf)?;
            let header = Packet::decode_header(&header_buf)?;
            if header.size > crate::protocol::MAX_PACKET_BYTES {
                return Err(OpenRgbError::Protocol(format!(
                    "OpenRGB packet size {} exceeds limit",
                    header.size
                )));
            }
            let mut payload = vec![0u8; header.size as usize];
            if header.size > 0 {
                self.stream.read_exact(&mut payload)?;
            }
            // Device-list updates can arrive unsolicited; skip them and keep
            // waiting for the reply to the request we just sent.
            if header.packet_id == 100 {
                continue;
            }
            return Ok(Packet { header, payload });
        }
    }
}
