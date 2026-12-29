use std::env;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, UdpSocket, TcpListener, TcpStream};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

const TCP_PORT: u16 = 47631;
const UDP_PORT: u16 = 47632;
const DISCOVER: &[u8] = b"RSL_DISCOVER_1";

#[derive(Clone, Debug)]
struct Device {
    name: String,
    addr: SocketAddr,
}

fn device_name() -> String {
    env::var("RSL_NAME")
        .or_else(|_| env::var("COMPUTERNAME"))
        .or_else(|_| env::var("HOSTNAME"))
        .ok()
        .filter(|name| !name.trim().is_empty())
        .or_else(|| {
            Command::new("hostname")
                .output()
                .ok()
                .filter(|output| output.status.success())
                .map(|output| String::from_utf8_lossy(&output.stdout).trim().to_string())
                .filter(|name| !name.is_empty())
        })
        .unwrap_or_else(|| "RSL-device".to_string())
        .replace(' ', "_")
        .replace('\n', "_")
        .replace('\r', "_")
}

fn discover_devices(udp_port: u16) -> io::Result<Vec<Device>> {
    let socket = UdpSocket::bind(("0.0.0.0", 0))?;
    socket.set_broadcast(true)?;
    socket.set_read_timeout(Some(Duration::from_millis(250)))?;
    socket.send_to(DISCOVER, ("255.255.255.255", udp_port))?;

    let mut devices = Vec::new();
    let deadline = std::time::Instant::now() + Duration::from_millis(900);
    let mut buffer = [0u8; 512];

    while std::time::Instant::now() < deadline {
        match socket.recv_from(&mut buffer) {
            Ok((size, source)) => {
                let message = String::from_utf8_lossy(&buffer[..size]);
                let fields: Vec<&str> = message.trim().splitn(3, ' ').collect();
                if fields.len() == 3 && fields[0] == "RSL_DEVICE" {
                    if let Ok(port) = fields[2].parse::<u16>() {
                        let device = Device {
                            name: fields[1].to_string(),
                            addr: SocketAddr::new(source.ip(), port),
                        };
                        if !devices.iter().any(|d: &Device| d.addr == device.addr) {
                            devices.push(device);
                        }
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock
                || e.kind() == io::ErrorKind::TimedOut => {}
            Err(e) => return Err(e),
        }
    }

    devices.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    Ok(devices)
}

fn list_devices(devices: &[Device]) {
    if devices.is_empty() {
        println!("No RSL receivers found.");
        return;
    }
    println!("Available RSL devices:\n");
    for (i, device) in devices.iter().enumerate() {
        println!("[{}]  {:<20} {}", i + 1, device.name, device.addr);
    }
}

fn handle_client(stream: TcpStream, output: Arc<Mutex<io::Stdout>>) {
    let peer = stream.peer_addr().ok();
    let mut reader = BufReader::new(stream);
    let mut header = String::new();

    if reader.read_line(&mut header).is_err() || !header.starts_with("RSL1 ") {
        eprintln!("Rejected invalid RSL stream from {:?}", peer);
        return;
    }

    let sender = header.trim_end().strip_prefix("RSL1 ").unwrap_or("unknown");
    eprintln!("RSL: receiving from {} ({:?})", sender, peer);

    let mut stdout = match output.lock() {
        Ok(lock) => lock,
        Err(_) => return,
    };
    let _ = io::copy(&mut reader, &mut *stdout);
    let _ = stdout.flush();
    eprintln!("RSL: stream from {} closed", sender);
}

fn listen(tcp_port: u16, udp_port: u16) -> io::Result<()> {
    let name = device_name();
    let tcp = TcpListener::bind(("0.0.0.0", tcp_port))?;
    let udp = UdpSocket::bind(("0.0.0.0", udp_port))?;
    udp.set_read_timeout(Some(Duration::from_millis(500)))?;

    println!("RSL receiver: {} (TCP {})", name, tcp_port);
    println!("Discovery: UDP {}", udp_port);
    println!("Listening for LAN senders. Press Ctrl+C to stop.");

    let discovery_name = name.clone();
    thread::spawn(move || {
        let mut buffer = [0u8; 128];
        loop {
            match udp.recv_from(&mut buffer) {
                Ok((size, source)) if &buffer[..size] == DISCOVER => {
                    let response = format!("RSL_DEVICE {} {}", discovery_name, tcp_port);
                    let _ = udp.send_to(response.as_bytes(), source);
                }
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::WouldBlock
                    || e.kind() == io::ErrorKind::TimedOut => {}
                Err(e) => {
                    eprintln!("RSL discovery error: {}", e);
                    break;
                }
            }
        }
    });

    let output = Arc::new(Mutex::new(io::stdout()));
    for incoming in tcp.incoming() {
        match incoming {
            Ok(stream) => {
                let output = Arc::clone(&output);
                thread::spawn(move || handle_client(stream, output));
            }
            Err(e) => eprintln!("RSL connection error: {}", e),
        }
    }
    Ok(())
}

fn send_to(device: &Device) -> io::Result<()> {
    let mut stream = TcpStream::connect_timeout(&device.addr, Duration::from_secs(5))?;
    stream.set_nodelay(true)?;
    writeln!(stream, "RSL1 {}", device_name())?;
    io::copy(&mut io::stdin().lock(), &mut stream)?;
    stream.flush()?;
    Ok(())
}

fn parse_port(value: &str) -> u16 {
    match value.parse::<u16>() {
        Ok(port) if port != 0 => port,
        _ => {
            eprintln!("Invalid port '{}'. Use a port from 1 to 65535.", value);
            std::process::exit(2);
        }
    }
}

fn usage() {
    println!("Receive Send Log (RSL) 0.1.0\\n");
    println!("USAGE:");
    println!("  rsl --listen");
    println!("      Start listening for incoming logs.");
    println!("  rsl --list-devices");
    println!("      Find available receivers on the LAN.");
    println!("  rsl --send-to <DEVICE_NUMBER>");
    println!("      Send stdin to a discovered receiver.");
    println!("  rsl --send-to <IP:PORT>");
    println!("      Send stdin directly to an IP address.");
    println!("  rsl --help");
    println!("      Show this help.");
    println!("\\nDEFAULT PORTS:");
    println!("  TCP {}  Log streaming", TCP_PORT);
    println!("  UDP {}  Automatic device discovery", UDP_PORT);
    println!("\\nAUTOMATIC USAGE:");
    println!("  Receiver:");
    println!("    rsl --listen");
    println!("  Sender:");
    println!("    echo hello | rsl --send-to 1");
    println!("  Device discovery and communication automatically use");
    println!("  the default ports above. No port configuration is needed.");
    println!("\\nCUSTOM PORTS (OPTIONAL):");
    println!("  These options are only needed if you want to change");
    println!("  the default ports manually.");
    println!("  rsl --listen <TCP_PORT> <UDP_PORT>");
    println!("  rsl --list-devices <UDP_PORT>");
    println!("  rsl --send-to <DEVICE_NUMBER> <UDP_PORT>");
    println!("\\nEXAMPLES:");
    println!("  rsl --listen 50000 50001");
    println!("  rsl --list-devices 50001");
    println!("  echo hello | rsl --send-to 1 50001");
    println!("  echo hello | rsl --send-to 192.168.1.10:50000");
}

fn main() {
    let args: Vec<String> = env::args().skip(1).collect();
    let result = match args.first().map(String::as_str) {
        Some("--listen") => {
            if args.len() > 3 {
                usage();
                std::process::exit(2);
            }
            let tcp_port = args.get(1).map(|v| parse_port(v)).unwrap_or(TCP_PORT);
            let udp_port = args.get(2).map(|v| parse_port(v)).unwrap_or(UDP_PORT);
            listen(tcp_port, udp_port)
        }
        Some("--list-devices") => {
            if args.len() > 2 {
                usage();
                std::process::exit(2);
            }
            let udp_port = args.get(1).map(|v| parse_port(v)).unwrap_or(UDP_PORT);
            discover_devices(udp_port).map(|devices| list_devices(&devices))
        }
        Some("--send-to") if args.len() >= 2 && args.len() <= 3 => {
            let target = &args[1];
            let udp_port = args.get(2).map(|v| parse_port(v)).unwrap_or(UDP_PORT);
            let device = if let Ok(index) = target.parse::<usize>() {
                match discover_devices(udp_port) {
                    Ok(devices) => {
                        if index == 0 || index > devices.len() {
                            eprintln!("RSL: device number {} was not found.", index);
                            return;
                        }
                        devices[index - 1].clone()
                    }
                    Err(e) => {
                        eprintln!("RSL discovery failed: {}", e);
                        return;
                    }
                }
            } else {
                if args.len() == 3 {
                    eprintln!("The UDP port is only used with a discovered device number.");
                    std::process::exit(2);
                }
                match target.parse::<SocketAddr>() {
                    Ok(addr) => Device { name: addr.to_string(), addr },
                    Err(_) => {
                        eprintln!("Invalid target '{}'. Use a device number or IP:PORT.", target);
                        return;
                    }
                }
            };
            eprintln!("RSL: sending to {} ({})", device.name, device.addr);
            send_to(&device)
        }
        Some("--help") | Some("-h") | None => {
            usage();
            return;
        }
        _ => {
            usage();
            std::process::exit(2);
        }
    };

    if let Err(e) = result {
        eprintln!("RSL error: {}", e);
        std::process::exit(1);
    }
}
